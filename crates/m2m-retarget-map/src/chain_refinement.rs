//! Pure bounded refinement plan for explicitly confirmed ordinary TRS chains.
//! Does not mutate a rig, asset, stored clip, or skin. The host must stage an
//! atomic transaction, validate all animation channels (including non-TRS and
//! morph channels), and independently validate the exported scene.
//!
//! Proof: insert constant pure translations A_i in the existing parent's local
//! coordinates. Rebase the original child by -A_last, leaving rotation/scale
//! unchanged. P(t)*A_last*A_last^-1*C(t)=P(t)*C(t), including nonuniform scales.
//! New inverse bind is A_i^-1*IBM_parent, hence new skin matrix equals the
//! original donor's for every unchanged authored pose. The same relation holds
//! for appended static descendants of an original leaf. Only the exact donor's
//! existing influence can be reassigned to such a new joint without changing
//! old deformation. No allocation of stable IDs or automatic weight change.
use std::collections::{BTreeMap, BTreeSet};
pub type StableId = u64;
pub type Vec3 = [f64; 3];
/// Column-major affine matrix, same convention as glTF.
pub type Mat4 = [f64; 16];
pub const MAX_JOINTS: usize = 256;
const MAX_TRANSLATION_KEYS: usize = 1_000_000;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub id: StableId,
    pub parent: Option<StableId>,
    /// Original default local position. Rotation/scale are preserved by host.
    pub bind_translation: Vec3,
    /// Original inverse-bind matrix in this skin's common mesh space.
    pub inverse_bind: Mat4,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Insert {
    pub id: StableId,
    /// Open fraction along existing parent-to-child bind translation.
    pub fraction: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Subdivide {
    pub parent: StableId,
    pub child: StableId,
    pub inserts: Vec<Insert>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppendJoint {
    pub id: StableId,
    /// Offset in the preceding unrotated/identity-scaled new joint's local frame.
    /// For the first new joint this is the original leaf's local frame.
    pub offset: Vec3,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Append {
    pub leaf: StableId,
    pub joints: Vec<AppendJoint>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGraph,
    InvalidBind,
    InvalidRequest,
    DuplicateId,
    DuplicateEdge,
    EndpointNotLeaf,
    JointBudget,
    NonFinite,
    InvalidChannel,
    InvalidWeightRow,
    TransferNotProven,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewJoint {
    pub id: StableId,
    pub parent: StableId,
    pub local_translation: Vec3,
    pub local_rotation: [f64; 4],
    pub local_scale: Vec3,
    pub inverse_bind: Mat4,
    /// Only this original joint's influence can be reassigned to this new ID.
    pub donor: StableId,
    /// Cumulative static translation relative to donor, for proof/readback.
    pub donor_offset: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExistingEdit {
    pub child: StableId,
    pub old_parent: StableId,
    pub new_parent: StableId,
    pub old_bind_translation: Vec3,
    pub new_bind_translation: Vec3,
    /// Subtract from every existing local translation VALUE (not derivatives).
    pub translation_subtract: Vec3,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Original skin slots remain byte-order stable; new IDs append in stable-ID order.
    skin_order: Vec<StableId>,
    /// Parent-first graph traversal is independent of skin slot order.
    parent_first: Vec<StableId>,
    inserted: Vec<NewJoint>,
    existing_edits: Vec<ExistingEdit>,
    original_ids: BTreeSet<StableId>,
}
fn finite(v: Vec3) -> bool {
    v.iter().all(|v| v.is_finite())
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn mul(a: Vec3, x: f64) -> Vec3 {
    a.map(|v| v * x)
}
fn length(a: Vec3) -> f64 {
    a[0].hypot(a[1]).hypot(a[2])
}
fn valid_affine(m: Mat4) -> bool {
    if m.iter().any(|v| !v.is_finite()) || [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.] {
        return false;
    }
    // Scale each column first; reject singular linear part without overflowing.
    let mut c = [[0.; 3]; 3];
    for i in 0..3 {
        let col = [m[4 * i], m[4 * i + 1], m[4 * i + 2]];
        let n = col.iter().map(|x| x.abs()).fold(0., f64::max);
        if n == 0. {
            return false;
        }
        c[i] = col.map(|x| x / n);
    }
    let determinant = c[0][0] * (c[1][1] * c[2][2] - c[1][2] * c[2][1])
        - c[0][1] * (c[1][0] * c[2][2] - c[1][2] * c[2][0])
        + c[0][2] * (c[1][0] * c[2][1] - c[1][1] * c[2][0]);
    determinant.is_finite() && determinant.abs() > 1e-12
}
/// T(-offset) * original IBM. Affine input already checked.
fn donor_inverse_bind(original: Mat4, offset: Vec3) -> Result<Mat4, Error> {
    let mut result = original;
    // Left-multiplication changes only affine translation; old linear part is exact.
    for i in 0..3 {
        result[12 + i] -= offset[i];
    }
    if result.iter().any(|v| !v.is_finite()) {
        return Err(Error::NonFinite);
    }
    Ok(result)
}
fn order(parents: &BTreeMap<StableId, Option<StableId>>) -> Result<Vec<StableId>, Error> {
    let mut roots = BTreeSet::new();
    let mut children = BTreeMap::<StableId, Vec<StableId>>::new();
    for (&id, &parent) in parents {
        match parent {
            Some(p) if p != id && parents.contains_key(&p) => {
                children.entry(p).or_default().push(id)
            }
            Some(_) => return Err(Error::InvalidGraph),
            None => {
                roots.insert(id);
            }
        }
    }
    let mut result = Vec::with_capacity(parents.len());
    while let Some(id) = roots.pop_first() {
        result.push(id);
        if let Some(c) = children.get(&id) {
            roots.extend(c.iter().copied());
        }
    }
    if result.len() != parents.len() {
        return Err(Error::InvalidGraph);
    }
    Ok(result)
}
fn new_joint(
    id: StableId,
    parent: StableId,
    local: Vec3,
    cumulative: Vec3,
    donor: &Joint,
) -> Result<NewJoint, Error> {
    if !finite(local) || !finite(cumulative) {
        return Err(Error::NonFinite);
    }
    if length(local) == 0. || !length(local).is_finite() {
        return Err(Error::InvalidRequest);
    }
    Ok(NewJoint {
        id,
        parent,
        local_translation: local,
        local_rotation: [0., 0., 0., 1.],
        local_scale: [1.; 3],
        inverse_bind: donor_inverse_bind(donor.inverse_bind, cumulative)?,
        donor: donor.id,
        donor_offset: cumulative,
    })
}
/// Convert explicitly confirmed bind-space surface points (in the skin's
/// mesh bind coordinate system) to the append chain's local translation
/// offsets. Caller must prove that the provided IBM uses this same space.
/// No inverse of the leaf's scaled/rotated world matrix is recomputed.
pub fn append_from_mesh_points(leaf: &Joint, points: &[(StableId, Vec3)]) -> Result<Append, Error> {
    if points.is_empty() || points.len() > MAX_JOINTS {
        return Err(Error::JointBudget);
    }
    if !valid_affine(leaf.inverse_bind) {
        return Err(Error::InvalidBind);
    }
    let mut previous = [0.; 3];
    let mut ids = BTreeSet::new();
    let mut joints = Vec::with_capacity(points.len());
    for &(id, p) in points {
        if id == leaf.id || !ids.insert(id) {
            return Err(Error::DuplicateId);
        }
        if !finite(p) {
            return Err(Error::NonFinite);
        }
        let local = std::array::from_fn(|r| {
            leaf.inverse_bind[r] * p[0]
                + leaf.inverse_bind[4 + r] * p[1]
                + leaf.inverse_bind[8 + r] * p[2]
                + leaf.inverse_bind[12 + r]
        });
        let offset = sub(local, previous);
        if !finite(offset) || !length(offset).is_finite() {
            return Err(Error::NonFinite);
        }
        if length(offset) == 0. {
            return Err(Error::InvalidRequest);
        }
        joints.push(AppendJoint { id, offset });
        previous = local;
    }
    Ok(Append {
        leaf: leaf.id,
        joints,
    })
}

/// Original joints are supplied in their existing skin slot order, not
/// necessarily hierarchy order. Only ordinary local TRS parent/child motion is
/// admitted; host owns verification of transforms, skin space, and clip format.
pub fn propose(
    original: &[Joint],
    subdivisions: &[Subdivide],
    appends: &[Append],
) -> Result<Plan, Error> {
    if original.is_empty() || original.len() > MAX_JOINTS {
        return Err(Error::JointBudget);
    }
    let mut source = BTreeMap::new();
    let mut parents = BTreeMap::new();
    for joint in original {
        if !finite(joint.bind_translation) || !valid_affine(joint.inverse_bind) {
            return Err(Error::InvalidBind);
        }
        if source.insert(joint.id, joint).is_some() {
            return Err(Error::DuplicateId);
        }
        parents.insert(joint.id, joint.parent);
    }
    order(&parents)?;
    let original_ids = source.keys().copied().collect::<BTreeSet<_>>();
    let requested = subdivisions
        .iter()
        .map(|r| r.inserts.len())
        .chain(appends.iter().map(|r| r.joints.len()))
        .try_fold(0usize, |sum, n| sum.checked_add(n))
        .ok_or(Error::JointBudget)?;
    if requested > MAX_JOINTS - original.len() {
        return Err(Error::JointBudget);
    }
    // Bound even the number of empty/duplicate requests.
    if subdivisions.len() > MAX_JOINTS || appends.len() > MAX_JOINTS {
        return Err(Error::JointBudget);
    }
    let mut ids = original_ids.clone();
    let mut changed_edges = BTreeSet::new();
    let mut appended_leaves = BTreeSet::new();
    let mut inserted = Vec::new();
    let mut edits = Vec::new();
    for request in subdivisions {
        let donor = *source.get(&request.parent).ok_or(Error::InvalidRequest)?;
        let child = *source.get(&request.child).ok_or(Error::InvalidRequest)?;
        if child.parent != Some(donor.id)
            || request.inserts.is_empty()
            || length(child.bind_translation) == 0.
        {
            return Err(Error::InvalidRequest);
        }
        if !changed_edges.insert((donor.id, child.id)) {
            return Err(Error::DuplicateEdge);
        }
        let mut previous_fraction = 0.;
        let mut previous_offset = [0.; 3];
        let mut previous_id = donor.id;
        for i in &request.inserts {
            if !(0. ..1.).contains(&i.fraction) || i.fraction <= previous_fraction {
                return Err(Error::InvalidRequest);
            }
            if !ids.insert(i.id) {
                return Err(Error::DuplicateId);
            }
            let cumulative = mul(child.bind_translation, i.fraction);
            let local = sub(cumulative, previous_offset);
            inserted.push(new_joint(i.id, previous_id, local, cumulative, donor)?);
            parents.insert(i.id, Some(previous_id));
            previous_id = i.id;
            previous_fraction = i.fraction;
            previous_offset = cumulative;
        }
        let new_bind_translation = sub(child.bind_translation, previous_offset);
        if !finite(new_bind_translation) || length(new_bind_translation) == 0. {
            return Err(Error::InvalidRequest);
        }
        parents.insert(child.id, Some(previous_id));
        edits.push(ExistingEdit {
            child: child.id,
            old_parent: donor.id,
            new_parent: previous_id,
            old_bind_translation: child.bind_translation,
            new_bind_translation,
            translation_subtract: previous_offset,
        });
    }
    for request in appends {
        let donor = *source.get(&request.leaf).ok_or(Error::InvalidRequest)?;
        if original.iter().any(|j| j.parent == Some(donor.id)) {
            return Err(Error::EndpointNotLeaf);
        }
        if request.joints.is_empty() {
            return Err(Error::InvalidRequest);
        }
        if !appended_leaves.insert(donor.id) {
            return Err(Error::DuplicateEdge);
        }
        let mut parent = donor.id;
        let mut cumulative = [0.; 3];
        for i in &request.joints {
            if !ids.insert(i.id) {
                return Err(Error::DuplicateId);
            }
            cumulative = add(cumulative, i.offset);
            inserted.push(new_joint(i.id, parent, i.offset, cumulative, donor)?);
            parents.insert(i.id, Some(parent));
            parent = i.id;
        }
    }
    inserted.sort_by_key(|j| j.id);
    edits.sort_by_key(|j| j.child);
    let mut skin_order = original.iter().map(|j| j.id).collect::<Vec<_>>();
    skin_order.extend(inserted.iter().map(|j| j.id));
    Ok(Plan {
        skin_order,
        parent_first: order(&parents)?,
        inserted,
        existing_edits: edits,
        original_ids,
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TranslationKey {
    pub time: f64,
    pub value: Vec3,
    pub in_tangent: Option<Vec3>,
    pub out_tangent: Option<Vec3>,
}
impl Plan {
    pub fn skin_order(&self) -> &[StableId] {
        &self.skin_order
    }
    pub fn parent_first(&self) -> &[StableId] {
        &self.parent_first
    }
    pub fn inserted(&self) -> &[NewJoint] {
        &self.inserted
    }
    pub fn existing_edits(&self) -> &[ExistingEdit] {
        &self.existing_edits
    }

    /// Only a stable original child's local translation track is rebased.
    /// Absent track (empty slice) still uses rebased default bind position.
    /// Derivatives of a constant offset are zero; cubic tangents are unchanged.
    pub fn rewrite_translation(
        &self,
        id: StableId,
        interpolation: Interpolation,
        keys: &[TranslationKey],
    ) -> Result<Vec<TranslationKey>, Error> {
        if !self.original_ids.contains(&id) || keys.len() > MAX_TRANSLATION_KEYS {
            return Err(Error::InvalidChannel);
        }
        if keys.iter().enumerate().any(|(i, k)| {
            !k.time.is_finite()
                || k.time < 0.
                || !finite(k.value)
                || (i > 0 && keys[i - 1].time >= k.time)
                || k.in_tangent.is_some() != (interpolation == Interpolation::CubicSpline)
                || k.out_tangent.is_some() != (interpolation == Interpolation::CubicSpline)
                || k.in_tangent.is_some_and(|v| !finite(v))
                || k.out_tangent.is_some_and(|v| !finite(v))
        }) {
            return Err(Error::InvalidChannel);
        }
        let delta = self
            .existing_edits
            .iter()
            .find(|e| e.child == id)
            .map(|e| e.translation_subtract);
        keys.iter()
            .map(|k| {
                let mut k = *k;
                if let Some(d) = delta {
                    k.value = sub(k.value, d);
                }
                if !finite(k.value) {
                    return Err(Error::NonFinite);
                }
                Ok(k)
            })
            .collect()
    }
    /// Exact full-slot reassignments only. No weights created, split, removed,
    /// sorted, renormalized, or silently discarded. A caller seeking smoother
    /// secondary deformation must separately plan and verify new weight blends.
    pub fn transfer_row(
        &self,
        row: [Influence; 4],
        replace: [Option<StableId>; 4],
    ) -> Result<[Influence; 4], Error> {
        let sum: f64 = row.iter().map(|x| x.weight).sum();
        if row
            .iter()
            .any(|x| !self.original_ids.contains(&x.joint) || !(0. ..=1.).contains(&x.weight))
            || (sum - 1.).abs() > 1e-6
        {
            return Err(Error::InvalidWeightRow);
        }
        let mut out = row;
        for (slot, target) in replace.into_iter().enumerate() {
            if let Some(id) = target {
                if row[slot].weight == 0.
                    || !self
                        .inserted
                        .iter()
                        .any(|j| j.id == id && j.donor == row[slot].joint)
                {
                    return Err(Error::TransferNotProven);
                }
                out[slot].joint = id;
            }
        }
        Ok(out)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Influence {
    pub joint: StableId,
    pub weight: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone, Copy)]
    struct Trs {
        t: Vec3,
        angles: [f64; 2],
        s: Vec3,
    }
    fn identity() -> Mat4 {
        [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ]
    }
    // Independent general matrix multiplication, not the planner's translation-only formula.
    fn mm(a: Mat4, b: Mat4) -> Mat4 {
        std::array::from_fn(|i| {
            let row = i % 4;
            let col = i / 4;
            (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum()
        })
    }
    fn point(m: Mat4, v: [f64; 4]) -> [f64; 4] {
        std::array::from_fn(|r| (0..4).map(|k| m[k * 4 + r] * v[k]).sum())
    }
    fn local(t: Trs) -> Mat4 {
        let (zs, zc) = t.angles[0].sin_cos();
        let (ys, yc) = t.angles[1].sin_cos();
        let rz = [
            zc, zs, 0., 0., -zs, zc, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ];
        let ry = [
            yc, 0., -ys, 0., 0., 1., 0., 0., ys, 0., yc, 0., 0., 0., 0., 1.,
        ];
        let s = [
            t.s[0], 0., 0., 0., 0., t.s[1], 0., 0., 0., 0., t.s[2], 0., 0., 0., 0., 1.,
        ];
        let mut trans = identity();
        trans[12..15].copy_from_slice(&t.t);
        mm(mm(mm(trans, rz), ry), s)
    }
    // Independent Gauss-Jordan inverse for test fixture bind matrices.
    fn inverse(m: Mat4) -> Mat4 {
        let mut a = [[0.; 8]; 4];
        for i in 0..4 {
            for j in 0..4 {
                a[i][j] = m[j * 4 + i];
            }
            a[i][4 + i] = 1.;
        }
        for i in 0..4 {
            let pivot = (i..4)
                .max_by(|&r, &s| a[r][i].abs().total_cmp(&a[s][i].abs()))
                .unwrap();
            assert!(a[pivot][i].abs() > 1e-10);
            a.swap(i, pivot);
            let d = a[i][i];
            for v in &mut a[i] {
                *v /= d;
            }
            let row = a[i];
            for (r, v) in a.iter_mut().enumerate() {
                if r != i {
                    let d = v[i];
                    for j in 0..8 {
                        v[j] -= d * row[j];
                    }
                }
            }
        }
        std::array::from_fn(|i| a[i % 4][4 + i / 4])
    }
    fn near(a: Mat4, b: Mat4) {
        for i in 0..16 {
            assert!(
                (a[i] - b[i]).abs() < 2e-12,
                "matrix {i}: {} vs {}",
                a[i],
                b[i]
            );
        }
    }
    fn near_point(a: [f64; 4], b: [f64; 4]) {
        for i in 0..4 {
            assert!((a[i] - b[i]).abs() < 2e-12, "point {i}");
        }
    }
    fn fixture() -> (Vec<Joint>, BTreeMap<StableId, Trs>) {
        let t = BTreeMap::from([
            (
                10,
                Trs {
                    t: [0.3, -0.5, 0.2],
                    angles: [0.27, -0.43],
                    s: [1.2, 0.7, 1.9],
                },
            ),
            (
                20,
                Trs {
                    t: [1.0, 0.3, -0.4],
                    angles: [-0.31, 0.61],
                    s: [0.8, 1.4, 0.9],
                },
            ),
            (
                30,
                Trs {
                    t: [0.6, 0.1, 0.2],
                    angles: [0.38, 0.14],
                    s: [1.7, 0.6, 1.2],
                },
            ),
            (
                40,
                Trs {
                    t: [-0.5, 0.8, 0.1],
                    angles: [0.61, -0.23],
                    s: [1.1, 0.9, 1.3],
                },
            ),
        ]);
        let world = BTreeMap::from([
            (10, local(t[&10])),
            (20, mm(local(t[&10]), local(t[&20]))),
            (30, mm(mm(local(t[&10]), local(t[&20])), local(t[&30]))),
            (40, mm(local(t[&10]), local(t[&40]))),
        ]);
        // Original skin slot order is intentionally not parent-first.
        let original = [(30, Some(20)), (10, None), (40, Some(10)), (20, Some(10))]
            .into_iter()
            .map(|(id, parent)| Joint {
                id,
                parent,
                bind_translation: t[&id].t,
                inverse_bind: inverse(world[&id]),
            })
            .collect();
        (original, t)
    }
    fn requests() -> (Vec<Subdivide>, Vec<Append>) {
        (
            vec![
                Subdivide {
                    parent: 10,
                    child: 20,
                    inserts: vec![
                        Insert {
                            id: 103,
                            fraction: 0.25,
                        },
                        Insert {
                            id: 101,
                            fraction: 0.75,
                        },
                    ],
                },
                Subdivide {
                    parent: 20,
                    child: 30,
                    inserts: vec![Insert {
                        id: 105,
                        fraction: 0.5,
                    }],
                },
            ],
            vec![Append {
                leaf: 30,
                joints: vec![
                    AppendJoint {
                        id: 202,
                        offset: [0.2, 0.1, 0.],
                    },
                    AppendJoint {
                        id: 201,
                        offset: [0.2, -0.05, 0.1],
                    },
                ],
            }],
        )
    }
    fn old_world(original: &[Joint], t: &BTreeMap<StableId, Trs>) -> BTreeMap<StableId, Mat4> {
        // Recursive reference using original stable IDs, independent of plan traversal.
        fn fk(id: StableId, joints: &[Joint], t: &BTreeMap<StableId, Trs>) -> Mat4 {
            let j = joints.iter().find(|j| j.id == id).unwrap();
            let l = local(t[&id]);
            j.parent.map_or(l, |p| mm(fk(p, joints, t), l))
        }
        original
            .iter()
            .map(|j| (j.id, fk(j.id, original, t)))
            .collect()
    }
    fn refined_world(
        plan: &Plan,
        original: &[Joint],
        t: &BTreeMap<StableId, Trs>,
    ) -> BTreeMap<StableId, Mat4> {
        let mut world = BTreeMap::new();
        for id in &plan.parent_first {
            let (parent, trs) = if let Some(new) = plan.inserted.iter().find(|j| j.id == *id) {
                assert_eq!(new.local_rotation, [0., 0., 0., 1.]);
                (
                    Some(new.parent),
                    Trs {
                        t: new.local_translation,
                        angles: [0.; 2],
                        s: new.local_scale,
                    },
                )
            } else {
                let old = original.iter().find(|j| j.id == *id).unwrap();
                let mut trs = t[id];
                let mut parent = old.parent;
                if let Some(e) = plan.existing_edits.iter().find(|e| e.child == *id) {
                    let track = plan
                        .rewrite_translation(
                            *id,
                            Interpolation::Linear,
                            &[TranslationKey {
                                time: 0.,
                                value: trs.t,
                                in_tangent: None,
                                out_tangent: None,
                            }],
                        )
                        .unwrap();
                    trs.t = track[0].value;
                    parent = Some(e.new_parent);
                }
                (parent, trs)
            };
            let l = local(trs);
            world.insert(*id, parent.map_or(l, |p| mm(world[&p], l)));
        }
        world
    }
    #[test]
    fn stable_slots_and_independent_bind_inverse_proof() {
        let (source, t) = fixture();
        let (splits, ends) = requests();
        let p = propose(&source, &splits, &ends).unwrap();
        assert_eq!(p.skin_order, [30, 10, 40, 20, 101, 103, 105, 201, 202]);
        assert_eq!(p.parent_first.len(), p.skin_order.len());
        let old = old_world(&source, &t);
        let new = refined_world(&p, &source, &t);
        for j in &source {
            near(old[&j.id], new[&j.id]);
            near(mm(new[&j.id], j.inverse_bind), identity());
        }
        for j in &p.inserted {
            near(mm(new[&j.id], j.inverse_bind), identity());
        }
        let mut rev = splits.clone();
        rev.reverse();
        assert_eq!(p, propose(&source, &rev, &ends).unwrap());
    }
    #[test]
    fn true_nonuniform_animated_fk_and_four_slot_deformation_preserved() {
        let (source, bind) = fixture();
        let (splits, ends) = requests();
        let p = propose(&source, &splits, &ends).unwrap();
        let row = [
            Influence {
                joint: 10,
                weight: 0.125,
            },
            Influence {
                joint: 20,
                weight: 0.25,
            },
            Influence {
                joint: 30,
                weight: 0.375,
            },
            Influence {
                joint: 40,
                weight: 0.25,
            },
        ];
        let refined = p
            .transfer_row(row, [Some(101), Some(105), Some(201), None])
            .unwrap();
        assert_eq!(
            refined.map(|r| r.weight.to_bits()),
            row.map(|r| r.weight.to_bits())
        );
        assert_eq!(
            refined.iter().map(|r| r.weight).sum::<f64>().to_bits(),
            row.iter().map(|r| r.weight).sum::<f64>().to_bits()
        );
        let old_ibm = source
            .iter()
            .map(|j| (j.id, j.inverse_bind))
            .collect::<BTreeMap<_, _>>();
        let mut new_ibm = old_ibm.clone();
        new_ibm.extend(p.inserted.iter().map(|j| (j.id, j.inverse_bind)));
        for time in [0., 0.07, 0.33, 0.67, 1., 1.9, 3.2] {
            let mut animated = bind.clone();
            for (&id, trs) in &mut animated {
                let q = time * (id as f64 / 31.);
                trs.t = [
                    trs.t[0] + 0.2 * q.sin(),
                    trs.t[1] - 0.18 * q.cos(),
                    trs.t[2] + q * 0.1,
                ];
                trs.angles = [trs.angles[0] + q * 0.57, trs.angles[1] - q * 0.23];
                trs.s = [
                    trs.s[0] * (1. + 0.2 * q.sin()),
                    trs.s[1] * (1. + 0.3 * q.cos()),
                    trs.s[2] * (1. - 0.1 * q.sin()),
                ];
            }
            let old = old_world(&source, &animated);
            let new = refined_world(&p, &source, &animated);
            for j in &source {
                near(old[&j.id], new[&j.id]);
                near(
                    mm(old[&j.id], j.inverse_bind),
                    mm(new[&j.id], j.inverse_bind),
                );
            }
            for j in &p.inserted {
                near(
                    mm(new[&j.id], j.inverse_bind),
                    mm(old[&j.donor], old_ibm[&j.donor]),
                );
            }
            for vertex in [
                [0.4, 1.2, -0.9, 1.],
                [-1.2, 0.5, 2.1, 1.],
                [2.5, -1.7, 0.11, 1.],
            ] {
                let deform = |w: [Influence; 4],
                              world: &BTreeMap<StableId, Mat4>,
                              ibm: &BTreeMap<StableId, Mat4>| {
                    std::array::from_fn(|i| {
                        w.iter()
                            .map(|r| {
                                r.weight * point(mm(world[&r.joint], ibm[&r.joint]), vertex)[i]
                            })
                            .sum()
                    })
                };
                near_point(deform(row, &old, &old_ibm), deform(refined, &new, &new_ibm));
            }
        }
        assert_eq!(
            p.transfer_row(row, [Some(201), None, None, None]),
            Err(Error::TransferNotProven)
        );
    }
    #[test]
    fn all_interpolations_preserve_translation_shape_and_cubic_tangents() {
        let (source, _) = fixture();
        let (splits, ends) = requests();
        let p = propose(&source, &splits, &ends).unwrap();
        let edit = p.existing_edits.iter().find(|e| e.child == 20).unwrap();
        for mode in [
            Interpolation::Step,
            Interpolation::Linear,
            Interpolation::CubicSpline,
        ] {
            let tangent = (mode == Interpolation::CubicSpline).then_some([0.3, -0.12, 0.7]);
            let keys = [
                TranslationKey {
                    time: 0.,
                    value: [1., 0.2, 0.3],
                    in_tangent: tangent,
                    out_tangent: tangent,
                },
                TranslationKey {
                    time: 1.7,
                    value: [2., -3., 0.4],
                    in_tangent: tangent,
                    out_tangent: tangent,
                },
            ];
            let out = p.rewrite_translation(20, mode, &keys).unwrap();
            for (a, b) in keys.iter().zip(&out) {
                assert_eq!(
                    (a.time, a.in_tangent, a.out_tangent),
                    (b.time, b.in_tangent, b.out_tangent)
                );
                for (x, y) in a
                    .value
                    .into_iter()
                    .zip(add(b.value, edit.translation_subtract))
                {
                    assert!((x - y).abs() < 2e-15);
                }
            }
            for t in [0., 0.25, 0.5, 0.85, 1.] {
                let sample = |k: &[TranslationKey]| -> Vec3 {
                    match mode {
                        Interpolation::Step => {
                            if t < 1. {
                                k[0].value
                            } else {
                                k[1].value
                            }
                        }
                        Interpolation::Linear => add(mul(k[0].value, 1. - t), mul(k[1].value, t)),
                        Interpolation::CubicSpline => {
                            let dt = k[1].time - k[0].time;
                            let t2 = t * t;
                            let t3 = t2 * t;
                            add(
                                add(
                                    mul(k[0].value, 2. * t3 - 3. * t2 + 1.),
                                    mul(k[0].out_tangent.unwrap(), (t3 - 2. * t2 + t) * dt),
                                ),
                                add(
                                    mul(k[1].value, -2. * t3 + 3. * t2),
                                    mul(k[1].in_tangent.unwrap(), (t3 - t2) * dt),
                                ),
                            )
                        }
                    }
                };
                for (x, y) in sample(&keys)
                    .into_iter()
                    .zip(add(sample(&out), edit.translation_subtract))
                {
                    assert!((x - y).abs() < 2e-15);
                }
            }
            assert_eq!(p.rewrite_translation(40, mode, &keys).unwrap(), keys);
        }
    }
    #[test]
    fn converts_confirmed_mesh_points_using_original_leaf_inverse_bind() {
        let (source, t) = fixture();
        let leaf = source.iter().find(|j| j.id == 30).unwrap();
        let world = old_world(&source, &t);
        let m = world[&leaf.id];
        let a = point(m, [0.2, 0.1, 0., 1.]);
        let b = point(m, [0.4, 0.05, 0.1, 1.]);
        let append = append_from_mesh_points(
            leaf,
            &[(202, [a[0], a[1], a[2]]), (201, [b[0], b[1], b[2]])],
        )
        .unwrap();
        for (row, expected) in append
            .joints
            .iter()
            .zip([[0.2, 0.1, 0.], [0.2, -0.05, 0.1]])
        {
            for (x, y) in row.offset.into_iter().zip(expected) {
                assert!((x - y).abs() < 2e-15);
            }
        }
        let p = propose(&source, &[], &[append]).unwrap();
        assert_eq!(p.skin_order(), [30, 10, 40, 20, 201, 202]);
        let nw = refined_world(&p, &source, &t);
        near_point(point(nw[&202], [0., 0., 0., 1.]), a);
        near_point(point(nw[&201], [0., 0., 0., 1.]), b);
    }
    #[test]
    fn typed_refusals_id_graph_budget_invalid_inverse_bind_and_slot_rows() {
        let (source, _) = fixture();
        let (mut splits, ends) = requests();
        splits[0].inserts[0].id = 20;
        assert_eq!(propose(&source, &splits, &ends), Err(Error::DuplicateId));
        let (mut splits, ends) = requests();
        splits[0].inserts[1].fraction = 0.1;
        assert_eq!(propose(&source, &splits, &ends), Err(Error::InvalidRequest));
        let (splits, mut ends) = requests();
        ends[0].leaf = 10;
        assert_eq!(
            propose(&source, &splits, &ends),
            Err(Error::EndpointNotLeaf)
        );
        let (splits, ends) = requests();
        let mut bad = source.clone();
        bad[0].inverse_bind[15] = 0.;
        assert_eq!(propose(&bad, &splits, &ends), Err(Error::InvalidBind));
        let mut bad = source.clone();
        bad[1].parent = Some(30);
        assert_eq!(propose(&bad, &splits, &ends), Err(Error::InvalidGraph));
        let mut budget = ends.clone();
        budget[0].joints = vec![
            AppendJoint {
                id: 300,
                offset: [1., 0., 0.]
            };
            MAX_JOINTS
        ];
        assert_eq!(propose(&source, &splits, &budget), Err(Error::JointBudget));
        let p = propose(&source, &splits, &ends).unwrap();
        let row = [
            Influence {
                joint: 10,
                weight: 1.,
            },
            Influence {
                joint: 20,
                weight: 0.,
            },
            Influence {
                joint: 30,
                weight: 0.,
            },
            Influence {
                joint: 40,
                weight: 0.,
            },
        ];
        assert_eq!(
            p.transfer_row(row, [None, Some(105), None, None]),
            Err(Error::TransferNotProven)
        );
        let mut bad = row;
        bad[0].weight = 0.9;
        assert_eq!(p.transfer_row(bad, [None; 4]), Err(Error::InvalidWeightRow));
        assert_eq!(
            p.rewrite_translation(101, Interpolation::Linear, &[]),
            Err(Error::InvalidChannel)
        );
    }
}
