//! Source-authenticated FBX blend-shape projection into the existing canonical
//! scene morph slots, not a second morph evaluator. First qualified profile:
//! one full 100%-weight shape per channel, ordinary dense additive deltas.
//!
//! In-betweens, offset-weight variation, unlinked resources and animation
//! need separate qualified semantic projection and must never be flattened.
use crate::static_editor::{ImportError, Unsupported};
use m2m_scene::{MorphSlot, MorphTarget};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{Diagnostic, EdgeKind};
use std::collections::{BTreeMap, BTreeSet};

pub struct MeshMorphs {
    pub slots: Vec<MorphSlot>,
    pub targets: Vec<MorphTarget>,
    pub defaults: Vec<f64>,
}
const MAX_DENSE_ROWS: usize = 4_000_000;
fn bad(reason: &'static str) -> ImportError {
    ImportError::Unsupported(vec![Unsupported::MorphSource(reason)])
}
fn raw_id(id: Option<i64>) -> Result<i64, ImportError> {
    id.ok_or_else(|| bad("FBX blend resource missing source identity"))
}
fn unique_parent(
    parents: &BTreeMap<i64, Option<i64>>,
    from: i64,
    to: i64,
) -> Result<(), ImportError> {
    if parents.get(&from).copied().flatten() != Some(to) {
        return Err(bad(
            "FBX blend resource parent association differs from source",
        ));
    }
    Ok(())
}
/// Blender emits a mesh-only BindPose for shape-key geometry even with no
/// skeleton or skin. Admit this auxiliary record only when it duplicates
/// the exact effective mesh node transform and carries no additional pose.
pub fn verify_redundant_static_morph_poses(d: &Diagnostic) -> Result<(), ImportError> {
    // Blender writes an exact matrix while its Euler record is Float32-derived;
    // the actual -90 degree fixture differs by 1.63e-7. Keep a fixed 1e-6
    // absolute conversion bound, never a scale-relative positional relaxation.
    let s = &d.scene;
    if s.poses().is_empty() {
        return if d.evidence.objects.iter().any(|o| o.kind == b"Pose") {
            Err(bad("unrepresented raw static morph poses"))
        } else {
            Ok(())
        };
    }
    if !s.bones().is_empty() || !s.skin_deformers().is_empty() || s.blend_deformers().is_empty() {
        return Err(bad("nonredundant static blend bind pose"));
    }
    let mut ids = BTreeSet::new();
    let mut nodes = BTreeSet::new();
    for pose in s.poses() {
        let id = raw_id(pose.source_id)?;
        if !pose.is_bind_pose
            || !ids.insert(id)
            || pose.bone_poses.is_empty()
            || d.evidence
                .objects
                .iter()
                .filter(|o| o.id.0 == id && o.kind == b"Pose" && o.subtype == b"BindPose")
                .count()
                != 1
        {
            return Err(bad("unrepresented static morph pose inventory"));
        }
        for row in &pose.bone_poses {
            let n = s
                .nodes()
                .get(row.bone_node)
                .ok_or_else(|| bad("static morph pose node missing"))?;
            let mesh = n
                .mesh()
                .and_then(|i| s.meshes().get(i))
                .ok_or_else(|| bad("static morph pose is not a mesh"))?;
            if mesh.blend_deformers().is_empty()
                || !nodes.insert(row.bone_node)
                || m2m_scene::Affine64(row.bone_to_world.0)
                    .max_abs_difference(m2m_scene::Affine64(n.node_to_world().0))
                    > 1e-6
                || m2m_scene::Affine64(row.bone_to_parent.0)
                    .max_abs_difference(m2m_scene::Affine64(n.node_to_parent().0))
                    > 1e-6
            {
                return Err(bad(
                    "static morph bind pose differs from effective mesh transform",
                ));
            }
        }
    }
    let raw_count = d
        .evidence
        .objects
        .iter()
        .filter(|o| o.kind == b"Pose")
        .count();
    if raw_count != ids.len() {
        return Err(bad("unrepresented raw static morph poses"));
    }
    Ok(())
}
/// Source inventory proof: no orphan, generated or unassociated shape resource
/// may disappear behind a successful canonical projection.
pub fn verify_morph_inventory(d: &Diagnostic) -> Result<(), ImportError> {
    let s = &d.scene;
    let mut resource_ids = BTreeSet::new();
    for (kind, subtype, count, ids) in [
        (
            b"Deformer".as_slice(),
            b"BlendShape".as_slice(),
            s.blend_deformers().len(),
            s.blend_deformers()
                .iter()
                .map(|b| raw_id(b.source_id))
                .collect::<Result<BTreeSet<_>, _>>()?,
        ),
        (
            b"Deformer".as_slice(),
            b"BlendShapeChannel".as_slice(),
            s.blend_channels().len(),
            s.blend_channels()
                .iter()
                .map(|b| raw_id(b.source_id))
                .collect::<Result<BTreeSet<_>, _>>()?,
        ),
        (
            b"Geometry".as_slice(),
            b"Shape".as_slice(),
            s.blend_shapes().len(),
            s.blend_shapes()
                .iter()
                .map(|b| raw_id(b.source_id))
                .collect::<Result<BTreeSet<_>, _>>()?,
        ),
    ] {
        let raw = d
            .evidence
            .objects
            .iter()
            .filter(|o| o.kind == kind && o.subtype == subtype)
            .map(|o| o.id.0)
            .collect::<BTreeSet<_>>();
        if raw != ids || ids.len() != count {
            return Err(bad("FBX raw/public blend resource inventory mismatch"));
        }
        for id in ids {
            if !resource_ids.insert(id) {
                return Err(bad("duplicate FBX blend source ID"));
            }
        }
    }
    let mut parents = BTreeMap::new();
    for e in &d.evidence.edges {
        if e.kind == EdgeKind::Object && resource_ids.contains(&e.from.0) {
            parents
                .entry(e.from.0)
                .and_modify(|p| *p = None)
                .or_insert(Some(e.to.0));
        }
    }
    let mut deforms = BTreeSet::new();
    let mut channels = BTreeSet::new();
    let mut shapes = BTreeSet::new();
    for mesh in s.meshes() {
        for &di in mesh.blend_deformers() {
            if !deforms.insert(di) {
                return Err(bad("shared FBX blend deformer not yet qualified"));
            }
            let deform = s
                .blend_deformers()
                .get(di)
                .ok_or_else(|| bad("FBX blend deformer index"))?;
            let did = raw_id(deform.source_id)?;
            unique_parent(&parents, did, raw_id(mesh.source_id())?)?;
            for &ci in &deform.channels {
                if !channels.insert(ci) {
                    return Err(bad("shared FBX blend channel not yet qualified"));
                }
                let c = s
                    .blend_channels()
                    .get(ci)
                    .ok_or_else(|| bad("FBX blend channel index"))?;
                let cid = raw_id(c.source_id)?;
                unique_parent(&parents, cid, did)?;
                for key in &c.keyframes {
                    if !shapes.insert(key.shape) {
                        return Err(bad("shared FBX target shape not yet qualified"));
                    }
                    let shape = s
                        .blend_shapes()
                        .get(key.shape)
                        .ok_or_else(|| bad("FBX target shape index"))?;
                    unique_parent(&parents, raw_id(shape.source_id)?, cid)?;
                }
            }
        }
    }
    if deforms.len() != s.blend_deformers().len()
        || channels.len() != s.blend_channels().len()
        || shapes.len() != s.blend_shapes().len()
    {
        return Err(bad("unlinked FBX blend shape resources"));
    }
    Ok(())
}
pub fn project_mesh_morphs(
    d: &Diagnostic,
    mesh: &fbx_rs::Mesh,
    dense_budget: &mut usize,
    primitive_copies: usize,
) -> Result<MeshMorphs, ImportError> {
    let s = &d.scene;
    let points = mesh.positions().values().len();
    let corners = mesh.positions().indices();
    let mut out = MeshMorphs {
        slots: vec![],
        targets: vec![],
        defaults: vec![],
    };
    for &di in mesh.blend_deformers() {
        let deform = s
            .blend_deformers()
            .get(di)
            .ok_or_else(|| bad("FBX blend deformer index"))?;
        for &ci in &deform.channels {
            let channel = s
                .blend_channels()
                .get(ci)
                .ok_or_else(|| bad("FBX blend channel index"))?;
            let [key] = channel.keyframes.as_slice() else {
                return Err(bad("FBX in-between shape channels not yet qualified"));
            };
            if key.target_weight != 1.
                || channel.target_shape != Some(key.shape)
                || !(0.0..=1.0).contains(&channel.weight)
                || (key.effective_weight - channel.weight).abs() > 1e-12
            {
                return Err(bad(
                    "FBX nonstandard blend shape weight semantics not yet qualified",
                ));
            }
            let shape = s
                .blend_shapes()
                .get(key.shape)
                .ok_or_else(|| bad("FBX shape index"))?;
            let len = shape.offset_vertices.len();
            if len == 0
                || shape.position_offsets.len() != len
                || (!shape.normal_offsets.is_empty() && shape.normal_offsets.len() != len)
                || (!shape.offset_weights.is_empty()
                    && (shape.offset_weights.len() != len
                        || shape.offset_weights.iter().any(|&w| w != 1.)))
            {
                return Err(bad("unsupported FBX sparse blend offset extent/weights"));
            }
            if shape.offset_vertices.windows(2).any(|p| p[0] >= p[1]) {
                return Err(bad("nonunique FBX sparse blend offset index"));
            }
            let rows = points
                .checked_add(if shape.normal_offsets.is_empty() {
                    0
                } else {
                    corners.len()
                })
                .and_then(|n| n.checked_mul(primitive_copies))
                .ok_or_else(|| bad("FBX morph row count overflow"))?;
            *dense_budget = dense_budget
                .checked_add(rows)
                .filter(|n| *n <= MAX_DENSE_ROWS)
                .ok_or_else(|| bad("FBX morph dense row budget"))?;
            let mut deltas = vec![[0.; 3]; points];
            let mut normal_deltas = if shape.normal_offsets.is_empty() {
                None
            } else {
                Some(vec![[0.; 3]; points])
            };
            for (i, &cp) in shape.offset_vertices.iter().enumerate() {
                let cp = cp as usize;
                let target = deltas
                    .get_mut(cp)
                    .ok_or_else(|| bad("FBX sparse shape CP index"))?;
                let p = shape.position_offsets[i];
                if p.iter().any(|x| !x.is_finite()) {
                    return Err(bad("nonfinite FBX shape offset"));
                }
                *target = p;
                if let Some(n) = normal_deltas.as_mut() {
                    let v = shape.normal_offsets[i];
                    if v.iter().any(|x| !x.is_finite()) {
                        return Err(bad("nonfinite FBX normal offset"));
                    }
                    n[cp] = v;
                }
            }
            let normals = normal_deltas
                .map(|rows| {
                    corners
                        .iter()
                        .map(|&cp| {
                            rows.get(cp as usize)
                                .copied()
                                .ok_or_else(|| bad("FBX morph corner control point"))
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?;
            out.slots.push(MorphSlot {
                name: Some(channel.name.clone()),
            });
            out.defaults.push(channel.weight);
            out.targets.push(MorphTarget {
                position_deltas: Some(deltas),
                corner_normal_deltas: normals,
                corner_tangent_deltas: None,
            });
        }
    }
    Ok(out)
}
