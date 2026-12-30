//! Optional explicit Create seed from a previously authored ordinary GLB
//! hierarchy. The original source/takes are immutable. This is not a family
//! template or inferred new rig. Existing source weights are an independent
//! editable rebind baseline, never a silently selected generic solver.
use super::{affine, vec3, RiggingDraft};
use crate::{
    import_scene::{reflected_affine, ImportedModel, SourceScene},
    rigging_edit::bind_matrices,
};
use m2m_rig_catalog::{HandSkeletonType, SkeletonType};
use m2m_scene::{Affine64, BindEvidence, NodeId, RepresentableTrs};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig, Vertex};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const MAX_JOINTS: usize = 4096;
const MAX_INPUT: u64 = 64 * 1024 * 1024;
// Explicit source-vs-represented Float32 rest/IBM witness, not arbitrary
// changed bind pose: larger deviations require a separate bind-pose route.
const BIND_ABS_TOL: f64 = 1e-5;
const BIND_REL_TOL: f64 = 2e-6;
type Local = ([f32; 3], [f32; 4], [f32; 3]);
type SkinRow = ([u16; 4], [f32; 4]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthoredSeedInfo {
    pub source_sha256: String,
    pub original_take_count: usize,
    pub joint_count: usize,
    pub geometry_vertex_count: usize,
    pub root_joint: usize,
}
/// Distinct public draft route, deliberately not coercible to a template
/// RiggingDraft. Existing GTK/MCP family selectors must not publish
/// SkeletonType::None as an ordinary catalog family or run its solver.
/// Internally reuse exact geometry/edit/export implementation; expose only
/// supported authored-seed operations until a typed host route admits it.
#[derive(Clone)]
pub struct AuthoredSeedDraft {
    draft: RiggingDraft,
}
impl AuthoredSeedDraft {
    pub fn info(&self) -> &AuthoredSeedInfo {
        &self
            .draft
            .authored_seed
            .as_ref()
            .expect("constructed authored seed")
            .info
    }
    pub fn model(&self) -> &ImportedModel {
        &self.draft.model
    }
    pub fn mesh(&self) -> &crate::import_scene::MeshData {
        &self.draft.mesh
    }
    pub fn preview(&self) -> &SkinnedRig {
        &self.draft.preview
    }
    /// Stable custom-rig IDs/fingerprint for a future typed host route.
    /// The catalog family is deliberately not used to identify this graph.
    pub fn trusted(&self) -> Result<m2m_glb_animation_export::TrustedSkeleton, String> {
        crate::display_export::trusted(&self.draft.preview, "authored-seed")
    }

    pub fn is_bound(&self) -> bool {
        self.draft.bound
    }
    pub fn has_editor(&self) -> bool {
        self.draft.editor.is_some()
    }
    pub fn can_undo(&self) -> bool {
        self.draft.editor.as_ref().is_some_and(|e| e.can_undo())
    }
    pub fn can_redo(&self) -> bool {
        self.draft.editor.as_ref().is_some_and(|e| e.can_redo())
    }
    pub fn begin_edit(&mut self) -> Result<(), String> {
        self.draft.begin_edit()
    }
    pub fn set_independent(&mut self, value: bool) -> Result<(), String> {
        if self.draft.bound {
            return Err("Bound authored seed cannot be edited".into());
        }
        self.draft
            .editor
            .as_mut()
            .ok_or("Enter Edit Skeleton first")?
            .independent = value;
        Ok(())
    }
    pub fn edit_bone(
        &mut self,
        joint: usize,
        mode: crate::rigging_edit::EditMode,
        values: &[f64],
    ) -> Result<(), String> {
        self.draft.edit_bone(joint, mode, values)
    }
    pub fn edit_history(&mut self, redo: bool) -> Result<(), String> {
        self.draft.edit_history(redo)
    }
    pub fn suggest_joint_positions(&self) -> Result<super::GeometrySuggestions, String> {
        self.draft.suggest_joint_positions()
    }
    pub fn apply_reviewed_joint_positions(
        &mut self,
        rows: &[m2m_scene::auto_rig_centerline::JointProposal],
    ) -> Result<(), String> {
        self.draft.apply_reviewed_joint_positions(rows)
    }
    pub fn return_to_edit(&mut self) -> Result<(), String> {
        self.draft.return_to_edit()
    }
    pub fn restore_source_seed(&mut self) -> Result<(), String> {
        if self.draft.bound || self.draft.editor.is_none() {
            return Err("Return from unbound Edit Skeleton to authored source seed".into());
        }
        self.draft.restore_authored_seed()
    }
    pub fn rebind_authored_seed_weights(&mut self) -> Result<(), String> {
        self.draft.rebind_authored_seed_weights()
    }
    pub fn export_full_skin(&self) -> Result<Vec<u8>, String> {
        self.draft.export_full_skin()
    }
}
pub(super) struct AuthoredSeed {
    info: AuthoredSeedInfo,
    pub(super) root_slot: usize,
    original_locals: Vec<Local>,
    original_inverse_bind: Vec<Mat4>,
    children: Vec<Vec<usize>>,
    joint_nodes: Vec<usize>,
    joint_names: Vec<String>,
    rows: Vec<SkinRow>,
}
fn close(a: Affine64, b: Affine64) -> bool {
    a.finite()
        && b.finite()
        && a.0
            .iter()
            .zip(b.0)
            .all(|(&x, y)| (x - y).abs() <= BIND_ABS_TOL + BIND_REL_TOL * x.abs().max(y.abs()))
}
fn identity_pose(rig: &SkinnedRig) -> Result<(), String> {
    let mats = rig.skin_matrices(0.);
    if mats.len() != rig.joint_names.len()
        || mats.iter().any(|m| {
            m.iter()
                .zip(Mat4::identity().to_array())
                .any(|(&a, b)| !a.is_finite() || (a - b).abs() > 1e-5)
        })
    {
        return Err("Authored seed rest palette does not preserve independent geometry".into());
    }
    Ok(())
}
fn source_row(row: &[m2m_scene::Influence], joint_count: usize) -> Result<SkinRow, String> {
    if row.is_empty() || row.len() > 4 {
        return Err("Authored seed requires 1–4 source influence lanes; no truncation".into());
    }
    let mut joints = [0; 4];
    let mut weights = [0.; 4];
    for (i, w) in row.iter().enumerate() {
        if w.joint_slot as usize >= joint_count || !w.weight.is_finite() || w.weight < 0. {
            return Err("Invalid authored influence row".into());
        }
        joints[i] =
            u16::try_from(w.joint_slot).map_err(|_| "Authored seed joint index overflow")?;
        weights[i] = w.weight as f32;
    }
    let sum = weights.iter().map(|&w| f64::from(w)).sum::<f64>();
    if !sum.is_finite() || (sum - 1.).abs() > 1e-6 {
        return Err("Authored seed weights are not normalized; no implicit renormalization".into());
    }
    Ok((joints, weights))
}
fn check_topology(rig: &SkinnedRig, seed: &AuthoredSeed) -> Result<(), String> {
    if rig.joint_nodes != seed.joint_nodes
        || rig.joint_names != seed.joint_names
        || rig.nodes.len() != seed.original_locals.len()
        || rig
            .nodes
            .iter()
            .zip(&seed.children)
            .any(|(n, c)| &n.children != c)
        || rig.vertices.len() != seed.rows.len()
    {
        return Err(
            "Authored seed hierarchy or source row identity changed; review a new seed".into(),
        );
    }
    Ok(())
}
impl RiggingDraft {
    /// Explicit non-family seed admission. No implicit default path calls
    /// this. Only a single complete ordinary normalized GLB binding with a
    /// single joint root and default transforms agreeing with source inverse
    /// binds is admitted. No use of arbitrary names to assign anatomy.
    pub fn prepare_authored_seed(model: ImportedModel) -> Result<AuthoredSeedDraft, String> {
        let SourceScene::Glb(scene) = &model.source else {
            return Err(
                "Authored seed currently requires ordinary contained GLB/glTF, not FBX/nonordinary"
                    .into(),
            );
        };
        let s = scene.scene();
        let mut instances = s
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.instance.as_ref().map(|ins| (i, ins)));
        let (node, instance) = instances
            .next()
            .ok_or("Authored seed needs one skinned source mesh instance")?;
        if instances.next().is_some() || s.bindings.len() != 1 || s.skins.len() != 1 {
            return Err("Authored seed currently requires one complete skinned mesh instance and one skin; no merging".into());
        }
        let binding = s
            .bindings
            .get(
                instance
                    .binding
                    .ok_or("Authored source mesh has no skin")?
                    .index(),
            )
            .ok_or("Source binding missing")?;
        if !binding.deformation.is_linear_normalized()
            || !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette)
            || binding.mesh != instance.mesh
            || instance.geometry_to_node != Affine64::IDENTITY
        {
            return Err("Authored seed requires ordinary linear normalized inverse-bind geometry; nonordinary attachment refused".into());
        }
        let skin = &s.skins[binding.skin.index()];
        let ibm = skin
            .inverse_bind_palette
            .as_ref()
            .ok_or("Authored seed needs actual source inverse binds")?;
        if skin.joints.is_empty()
            || skin.joints.len() > MAX_JOINTS
            || ibm.len() != skin.joints.len()
        {
            return Err("Unsupported authored seed joint palette".into());
        }
        let node_to_slot = skin
            .joints
            .iter()
            .enumerate()
            .map(|(i, j)| (j.index(), i))
            .collect::<HashMap<_, _>>();
        if node_to_slot.len() != skin.joints.len() {
            return Err("Ambiguous authored seed joint palette".into());
        }
        let mut roots = Vec::new();
        let mut names = BTreeSet::new();
        for (i, j) in skin.joints.iter().enumerate() {
            let n = &s.nodes[j.index()];
            if n.name.is_empty() || !names.insert(n.name.as_str()) {
                return Err("Authored seed requires unique stable joint names".into());
            }
            let mut parent = n.parent;
            if parent.is_none_or(|p| !node_to_slot.contains_key(&p.index())) {
                roots.push(i);
                // Nonbone ancestors outside the one joint root are retained
                // exactly. Intervening nonbone ancestry inside a chain is a
                // different editing hierarchy; refuse instead of collapsing.
                while let Some(p) = parent {
                    if node_to_slot.contains_key(&p.index()) {
                        return Err("Authored seed contains intervening nonjoint ancestor".into());
                    }
                    parent = s.nodes[p.index()].parent;
                }
            }
        }
        let [root_slot] = roots.as_slice() else {
            return Err(
                "Multi-root authored seed needs explicit separate hierarchy qualification".into(),
            );
        };
        let root_slot = *root_slot;
        let geometry_world = scene
            .geometry_world(NodeId::new(node as u32))
            .ok_or("Missing source geometry world")?;
        if geometry_world.inverse().is_none() {
            return Err("Singular authored seed geometry world".into());
        }
        for (&j, &bind) in skin.joints.iter().zip(ibm) {
            let world = scene.world(j).ok_or("Source joint world missing")?;
            if !close(world.compose(bind), geometry_world) {
                return Err("Authored default pose disagrees with inverse-bind pose; no guessed bind/rest conversion".into());
            }
        }
        let mesh = &s.meshes[instance.mesh.index()];
        if !mesh.morph_slots.is_empty() {
            return Err(
                "Authored seed with morph geometry requires separate seed/rest qualification"
                    .into(),
            );
        }
        // Match the exact existing geometry_preview corner expansion,
        // including reflected winding and unreferenced attribute rows.
        let reflected = reflected_affine(geometry_world)?;
        let mut rows = Vec::new();
        for &pi in &mesh.primitives {
            let p = &s.primitives[pi.index()];
            let inf = binding
                .influences
                .iter()
                .find(|r| r.primitive == pi)
                .ok_or("Missing source influence rows")?;
            if inf.rows.len() != p.positions.len() {
                return Err("Authored position/influence cardinality mismatch".into());
            }
            let expanded_count = p
                .triangles
                .len()
                .checked_mul(3)
                .and_then(|n| n.checked_add(p.unreferenced_corners().count()))
                .and_then(|n| n.checked_add(rows.len()))
                .ok_or("Authored seed expanded geometry extent overflow")?;
            if expanded_count > 1_000_000 {
                return Err("Authored seed expanded geometry exceeds budget".into());
            }
            rows.try_reserve_exact(expanded_count - rows.len())
                .map_err(|_| "Authored seed row allocation")?;
            for tri in &p.triangles {
                let mut corners = tri.map(|i| i as usize);
                if reflected {
                    corners.swap(1, 2);
                }
                for corner in corners {
                    let i = p.corner_to_position[corner] as usize;
                    rows.push(source_row(&inf.rows[i], skin.joints.len())?);
                }
            }
            for c in p.unreferenced_corners() {
                rows.push(source_row(
                    &inf.rows[p.corner_to_position[c] as usize],
                    skin.joints.len(),
                )?);
            }
            if rows.len() > 1_000_000 {
                return Err("Authored seed expanded geometry exceeds budget".into());
            }
        }
        let bytes = crate::import_scene::read(model.preview_path(), MAX_INPUT)?;
        let sha = crate::display_adjustment::sha(&bytes);
        let mut preview = SkinnedRig::load_bytes_with_preview_decoder(
            &bytes,
            crate::retarget::desktop_preview_texture,
        )
        .map_err(|e| format!("Authored seed native source: {e}"))?;
        if preview.joint_nodes != skin.joints.iter().map(|j| j.index()).collect::<Vec<_>>()
            || preview.nodes.len() != s.nodes.len()
            || preview.joint_names.len() != skin.joints.len()
        {
            return Err("Native authored joint palette differs from canonical source".into());
        }
        for (&j, name) in skin.joints.iter().zip(&preview.joint_names) {
            if &s.nodes[j.index()].name != name {
                return Err("Native authored joint identity differs".into());
            }
        }
        let mut parents = vec![None; preview.nodes.len()];
        for (i, n) in preview.nodes.iter().enumerate() {
            for &child in &n.children {
                if parents
                    .get_mut(child)
                    .ok_or("Native source child index")?
                    .replace(i)
                    .is_some()
                {
                    return Err("Native source hierarchy has multiple parents".into());
                }
            }
        }
        for (i, n) in preview.nodes.iter().enumerate() {
            let local = RepresentableTrs {
                translation: n.translation.map(f64::from),
                rotation: n.rotation.map(f64::from),
                scale: n.scale.map(f64::from),
            }
            .affine();
            if s.nodes[i].parent.map(|p| p.index()) != parents[i] || !close(local, s.nodes[i].local)
            {
                return Err(
                    "Native source hierarchy/local rest differs from canonical source".into(),
                );
            }
        }
        for (&canonical, rendered) in ibm.iter().zip(&preview.inverse_bind) {
            if !close(canonical, affine(*rendered)) {
                return Err("Native source inverse bind differs from admitted source".into());
            }
        }
        if preview.inverse_bind.len() != ibm.len() {
            return Err("Native source inverse bind count mismatch".into());
        }
        let original_take_count = s.clips.len();
        // Keep only independent authored hierarchy and admitted source rows.
        // Destroy neither the original user file nor its animation bytes.
        // Source skin/animation refs are removed from a new private copy.
        let model = Arc::new(model.into_geometry_for_rerig()?);
        let source_mesh = Arc::new(model.geometry_preview()?);
        if source_mesh.positions.len() != rows.len() || source_mesh.normals.len() != rows.len() {
            return Err("Independent geometry and admitted source weights differ".into());
        }
        let surfaces = crate::native_materials::SurfacePlan::from_model(&model, None)?;
        let mesh = source_mesh.clone();
        let root = u16::try_from(root_slot).map_err(|_| "Authored root palette index overflow")?;
        preview.vertices = mesh
            .positions
            .iter()
            .zip(&mesh.normals)
            .map(|(&p, &n)| {
                Ok(Vertex {
                    position: vec3(p)?,
                    normal: vec3(n)?,
                    joints: [root, 0, 0, 0],
                    weights: [1., 0., 0., 0.],
                    tex_coord: [0.; 2],
                    pbr_uv: [[0.; 2]; 6],
                    tangent: [0.; 4],
                    color: [1.; 4],
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        preview.indices = mesh.triangles.iter().flatten().copied().collect();
        preview.primitive_count = 1;
        preview.mesh_count = 1;
        preview.animation = None;
        // New independent mesh is flattened into aligned *world* positions,
        // so its exact current rest inverse world matrix is required, not the
        // old geometry-local IBM. Source default-vs-bind agreement above was
        // verified before converting coordinate space.
        preview.inverse_bind = bind_matrices(&preview)?;
        identity_pose(&preview)?;
        surfaces.apply(&mut preview)?;
        surfaces.apply_static_morph_tangents(&mut preview)?;
        let seed = AuthoredSeed {
            info: AuthoredSeedInfo {
                source_sha256: sha,
                original_take_count,
                joint_count: preview.joint_names.len(),
                geometry_vertex_count: rows.len(),
                root_joint: root_slot,
            },
            root_slot,
            original_locals: preview
                .nodes
                .iter()
                .map(|n| (n.translation, n.rotation, n.scale))
                .collect(),
            original_inverse_bind: preview.inverse_bind.clone(),
            children: preview.nodes.iter().map(|n| n.children.clone()).collect(),
            joint_nodes: preview.joint_nodes.clone(),
            joint_names: preview.joint_names.clone(),
            rows,
        };
        let tracking_name = preview.joint_names[root_slot].clone();
        Ok(AuthoredSeedDraft {
            draft: Self {
                model,
                mesh: mesh.clone(),
                source_mesh,
                geometry_transform: Affine64::IDENTITY,
                model_position: [0.; 3],
                template_scale_override: None,
                editor: None,
                hand_type: HandSkeletonType::AllFingers,
                weight_editor: None,
                working_bounds: Self::bounds_for(&mesh),
                family: SkeletonType::None,
                preview,
                bound: false,
                tracking_name,
                fitted_scale: 1.,
                reference_id: None,
                surfaces: Arc::new(surfaces),
                authored_seed: Some(Arc::new(seed)),
            },
        })
    }
    /// Explicit imported-weight rebind. Current edited joint transforms are
    /// the new bind pose; source weights are copied unchanged in their
    /// original expanded row order. No new automatic weight inference or
    /// family-specific solver. No old animation channels are installed.
    pub fn rebind_authored_seed_weights(&mut self) -> Result<(), String> {
        if self.bound || self.editor.is_none() {
            return Err("Enter unbound authored seed skeleton editing first".into());
        }
        let seed = self
            .authored_seed
            .as_ref()
            .ok_or("No authored seed selected")?;
        check_topology(&self.preview, seed)?;
        let mut candidate = self.preview.clone();
        candidate.inverse_bind = bind_matrices(&candidate)?;
        candidate.animation = None;
        identity_pose(&candidate)?;
        for (v, &(j, w)) in candidate.vertices.iter_mut().zip(&seed.rows) {
            v.joints = j;
            v.weights = w;
        }
        crate::rigging_weights::WeightEditor::validate(&candidate)?;
        self.preview = candidate;
        self.bound = true;
        self.weight_editor = None;
        Ok(())
    }
    pub(super) fn restore_authored_seed(&mut self) -> Result<(), String> {
        let seed = self
            .authored_seed
            .as_ref()
            .ok_or("No authored seed selected")?;
        check_topology(&self.preview, seed)?;
        let mut candidate = self.preview.clone();
        for (n, &(t, q, s)) in candidate.nodes.iter_mut().zip(&seed.original_locals) {
            n.translation = t;
            n.rotation = q;
            n.scale = s;
        }
        candidate
            .inverse_bind
            .clone_from(&seed.original_inverse_bind);
        for v in &mut candidate.vertices {
            v.joints = [seed.root_slot as u16, 0, 0, 0];
            v.weights = [1., 0., 0., 0.];
        }
        identity_pose(&candidate)?;
        self.preview = candidate;
        self.editor = None;
        self.weight_editor = None;
        self.bound = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_rows_neither_truncate_nor_normalize() {
        let row = [
            m2m_scene::Influence {
                joint_slot: 3,
                weight: 0.25,
            },
            m2m_scene::Influence {
                joint_slot: 1,
                weight: 0.75,
            },
        ];
        assert_eq!(
            source_row(&row, 4).unwrap(),
            ([3, 1, 0, 0], [0.25, 0.75, 0., 0.])
        );
        assert!(source_row(&[row[0]; 5], 4).is_err());
        assert!(source_row(&row[..1], 4).is_err());
        assert!(source_row(&row, 3).is_err());
    }
}
