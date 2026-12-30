//! Native model-rigging owner: source geometry remains imported and immutable;
//! the fitted reference skeleton is a real separate working scene. The native
//! skinning solver is the same qualified Rust pipeline as the existing editor.
use crate::{
    catalog::Assets,
    import_scene::{ImportedModel, MeshData},
};
use m2m_rig_catalog::{HandSkeletonType, SkeletonType};
use m2m_scene::Affine64;
use m2m_skin_core::{
    bone_midpoint::{median_inputs, tracking_distance, tracking_origin, WorldBone},
    calculate_skinning_pipeline_rows,
    weight_calculator::MedianRig,
    AdjacencyBudget, ExtremityBoneSnapshot, MedianCacheEntry, SkinningPipelineInput,
    SmootherBudget, Triangles,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig, Vertex};
use std::{collections::HashMap, sync::Arc};
#[path = "rigging_authored_seed.rs"]
mod authored_seed;
pub use authored_seed::{AuthoredSeedDraft, AuthoredSeedInfo};
#[path = "rigging_branch.rs"]
mod branch;
pub(crate) use branch::{review_spherical_geometry, CandidateReviewRefusal};
pub use branch::collision::*;
pub use branch::candidate_review;
pub use branch::DetachedDonorReport;
pub use branch::{
    BranchComponentIntent, BranchError, BranchExtendedDraft, BranchParentEvidence,
    BranchReceipt, BranchReviewIntent, BranchScope, BranchParticleChain, BranchSecondaryArtifacts, BranchSecondaryBridge, BranchSolverFrame,
};
fn affine(m: Mat4) -> Affine64 {
    let a = m.to_array();
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(a[i])))
}
fn matrix(a: Affine64) -> [f64; 16] {
    let v = a.0;
    [
        v[0], v[1], v[2], 0., v[3], v[4], v[5], 0., v[6], v[7], v[8], 0., v[9], v[10], v[11], 1.,
    ]
}
fn finite32(v: f64) -> Result<f32, String> {
    let x = v as f32;
    if !x.is_finite() {
        Err("Geometry outside native Float32 bounds".into())
    } else {
        Ok(x)
    }
}
fn vec3(v: [f64; 3]) -> Result<[f32; 3], String> {
    Ok([finite32(v[0])?, finite32(v[1])?, finite32(v[2])?])
}
fn median_rig(f: SkeletonType) -> Result<MedianRig, String> {
    Ok(match f {
        SkeletonType::Human => MedianRig::Human,
        SkeletonType::Fox => MedianRig::Fox,
        SkeletonType::Bird => MedianRig::Bird,
        SkeletonType::Dragon => MedianRig::Dragon,
        SkeletonType::Kaiju => MedianRig::Kaiju,
        SkeletonType::Spider => MedianRig::Spider,
        SkeletonType::Snake => MedianRig::Snake,
        SkeletonType::Fish => MedianRig::Fish,
        SkeletonType::Horse => MedianRig::Horse,
        _ => return Err("Unknown skeleton family".into()),
    })
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
/// Real nearest positive double-sided downward ray/triangle hit. No hit is
/// distinct from unavailable geometry, matching the original WeightCalculator.
fn down_hit(mesh: &MeshData, origin: [f64; 3]) -> Option<[f64; 3]> {
    let direction = [0., -1., 0.];
    let mut best = f64::INFINITY;
    for tri in &mesh.triangles {
        let a = mesh.positions[tri[0] as usize];
        let b = mesh.positions[tri[1] as usize];
        let c = mesh.positions[tri[2] as usize];
        let e1 = sub(b, a);
        let e2 = sub(c, a);
        let p = cross(direction, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-14 {
            continue;
        }
        let inv = 1. / det;
        let t = sub(origin, a);
        let u = dot(t, p) * inv;
        if !(0. ..=1.).contains(&u) {
            continue;
        }
        let q = cross(t, e1);
        let v = dot(direction, q) * inv;
        if v < 0. || u + v > 1. {
            continue;
        }
        let distance = dot(e2, q) * inv;
        if distance >= 0. && distance < best {
            best = distance;
        }
    }
    best.is_finite()
        .then_some([origin[0], origin[1] - best, origin[2]])
}
#[derive(Debug, Clone, Copy)]
pub enum ModelTransform {
    Translate([f64; 3]),
    RotateX,
    RotateY,
    RotateZ,
    AlignFloor,
    Reset,
}
pub fn validate_template_scale(scale: f64) -> Result<f64, String> {
    if !scale.is_finite()
        || !(0.1..=2.).contains(&scale)
        || (scale * 100. - (scale * 100.).round()).abs() > 1e-6
    {
        return Err("Skeleton scale must be 0.10–2.00 in 0.01 increments".into());
    }
    Ok((scale * 100.).round() / 100.)
}
#[derive(Clone)]
pub struct RiggingDraft {
    pub model: Arc<ImportedModel>,
    pub mesh: Arc<MeshData>,
    source_mesh: Arc<MeshData>,
    geometry_transform: Affine64,
    pub model_position: [f64; 3],
    pub template_scale_override: Option<f64>,
    pub editor: Option<crate::rigging_edit::SkeletonEditor>,
    pub hand_type: HandSkeletonType,
    pub weight_editor: Option<crate::rigging_weights::WeightEditor>,
    working_bounds: [[f64; 3]; 2],
    pub family: SkeletonType,
    pub preview: SkinnedRig,
    pub bound: bool,
    pub tracking_name: String,
    pub fitted_scale: f64,
    pub reference_id: Option<String>,
    surfaces: Arc<crate::native_materials::SurfacePlan>,
    authored_seed: Option<Arc<authored_seed::AuthoredSeed>>,
}
/// A global topology refusal still exposes the actual discovered paths;
/// no path is promoted to an accepted candidate in that case.
#[derive(Clone, Debug)]
pub struct GeometrySuggestions {
    pub paths: Vec<m2m_scene::auto_rig_centerline::ChainPath>,
    pub report:
        Result<m2m_scene::auto_rig_centerline::Report, m2m_scene::auto_rig_centerline::Error>,
}
impl RiggingDraft {
    pub fn prepare(
        assets: &Assets,
        model: ImportedModel,
        family: SkeletonType,
    ) -> Result<Self, String> {
        Self::prepare_source(assets, Arc::new(model), family, None, None, None)
    }
    /// The reference selection explicitly requests a new rig, like original
    /// Create's flatten_model. Only known bundled IDs may enter this route;
    /// arbitrary authored skinned imports continue to be refused.
    pub fn prepare_reference(
        assets: &Assets,
        id: &str,
        family: SkeletonType,
    ) -> Result<Self, String> {
        let row = assets
            .catalog
            .reference_models
            .iter()
            .find(|r| r.id == id)
            .ok_or("Unknown bundled reference model ID")?;
        let model = ImportedModel::open(&assets.path(&row.model_file)?)?;
        Self::prepare_source(assets, Arc::new(model), family, Some(id.into()), None, None)
    }
    /// Refitting reuses the already admitted immutable scene (including
    /// selected companions) instead of reopening any mutable owner file.
    pub fn refit(&self, assets: &Assets, family: SkeletonType) -> Result<Self, String> {
        if self.bound || self.editor.is_some() {
            return Err("Template refit requires idle model alignment".into());
        }
        self.refit_with_scale(assets, family, None)
    }
    pub fn refit_with_scale(
        &self,
        assets: &Assets,
        family: SkeletonType,
        scale: Option<f64>,
    ) -> Result<Self, String> {
        self.refit_with_options(assets, family, scale, None)
    }
    pub fn refit_with_options(
        &self,
        assets: &Assets,
        family: SkeletonType,
        scale: Option<f64>,
        hand: Option<HandSkeletonType>,
    ) -> Result<Self, String> {
        if self.authored_seed.is_some() {
            return Err("Authored seed is a distinct rig. Import a new geometry-only template draft to replace it.".into());
        }
        if hand.is_some() && family != SkeletonType::Human {
            return Err("Hand presets apply only to Human".into());
        }
        let hand = if family == SkeletonType::Human {
            hand.unwrap_or(if self.family == family {
                self.hand_type
            } else {
                HandSkeletonType::AllFingers
            })
        } else {
            HandSkeletonType::AllFingers
        };

        if self.bound || self.editor.is_some() {
            return Err("Template refit requires idle model alignment".into());
        }
        let scale = scale
            .map(validate_template_scale)
            .transpose()?
            .or(self.template_scale_override);
        let mut next = Self::prepare_source(
            assets,
            self.model.clone(),
            family,
            self.reference_id.clone(),
            scale,
            None,
        )?;
        next.update_geometry(self.geometry_transform, self.model_position)?;
        crate::rigging_edit::apply_hand_preset(&mut next.preview, hand)?;
        next.hand_type = hand;
        Ok(next)
    }
    /// Recompute the stock reference template from the actual current aligned
    /// geometry. Unlike the legacy scale/hand selector, this deliberately
    /// clears a previous absolute scale override. No anatomy placement or bind.
    pub fn auto_fit_to_working_bounds(&self, assets: &Assets) -> Result<Self, String> {
        if self.authored_seed.is_some() {
            return Err("Authored seed is not a stock template; use geometry centerline review or explicit new import".into());
        }
        if self.bound || self.editor.is_some() {
            return Err("Template auto-fit requires idle model alignment".into());
        }
        let mut next = Self::prepare_source(
            assets,
            self.model.clone(),
            self.family,
            self.reference_id.clone(),
            None,
            Some(self.working_bounds),
        )?;
        next.update_geometry(self.geometry_transform, self.model_position)?;
        crate::rigging_edit::apply_hand_preset(&mut next.preview, self.hand_type)?;
        next.hand_type = self.hand_type;
        Ok(next)
    }
    /// Content generation scoped to the current working geometry and exact
    /// template skeleton. Computed on the worker, never on a frame tick.
    pub(crate) fn geometry_review_generation(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"m2m-create-geometry-review-v1");
        h.update(self.family.key().as_bytes());
        for v in self.geometry_transform.0.into_iter().chain(self.model_position) {
            h.update(v.to_le_bytes());
        }
        h.update(self.mesh.positions.len().to_le_bytes());
        for row in &self.mesh.positions {
            for v in row { h.update(v.to_le_bytes()); }
        }
        h.update(self.mesh.triangles.len().to_le_bytes());
        for row in &self.mesh.triangles {
            for v in row { h.update(v.to_le_bytes()); }
        }
        h.update(self.preview.nodes.len().to_le_bytes());
        for node in &self.preview.nodes {
            for v in node.translation.into_iter().chain(node.rotation).chain(node.scale) {
                h.update(v.to_le_bytes());
            }
            h.update(node.children.len().to_le_bytes());
            for n in &node.children { h.update(n.to_le_bytes()); }
        }
        for (&node, name) in self.preview.joint_nodes.iter().zip(&self.preview.joint_names) {
            h.update(node.to_le_bytes());
            h.update(name.len().to_le_bytes());
            h.update(name.as_bytes());
        }
        for m in &self.preview.inverse_bind {
            for v in m.to_array() { h.update(v.to_le_bytes()); }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Genuine geometry-centerline proposal. Uses current transformed mesh
    /// rows, not raw pre-alignment bounds, and exact current template graph.
    /// The kernel does not create bones, move endpoints or bind weights.
    pub fn suggest_joint_positions(&self) -> Result<GeometrySuggestions, String> {
        use m2m_scene::{
            auto_rig_centerline::{discover_paths, propose, Options},
            Primitive,
        };
        if self.bound || self.editor.is_none() {
            return Err("Geometry joint proposal requires unbound Edit Skeleton".into());
        }
        let n = self.mesh.positions.len();
        let corner_to_position = (0..n)
            .map(|i| u32::try_from(i).map_err(|_| "Geometry position index overflow".to_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        let primitive = Primitive {
            positions: self.mesh.positions.clone(),
            corner_to_position,
            triangles: self.mesh.triangles.clone(),
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        };
        let template = crate::rigging_edit::geometry_template_joints(&self.preview)?;
        let paths = discover_paths(&template)
            .map_err(|e| format!("Geometry chain discovery refused: {e:?}"))?;
        let report = propose(&primitive, &template, &paths, Options::default());
        Ok(GeometrySuggestions { paths, report })
    }
    /// Worker-owned candidate only. Explicit path selection + preview before
    /// the host installs this draft; history stores one atomic undo step.
    pub fn apply_reviewed_joint_positions(
        &mut self,
        rows: &[m2m_scene::auto_rig_centerline::JointProposal],
    ) -> Result<(), String> {
        if self.bound {
            return Err("Cannot reposition a bound model".into());
        }
        self.editor
            .as_mut()
            .ok_or("Enter Edit Skeleton first")?
            .apply_reviewed_world_positions(&mut self.preview, rows)
    }
    pub fn begin_edit(&mut self) -> Result<(), String> {
        if self.bound || self.editor.is_some() {
            return Err("Skeleton editor requires idle model alignment".into());
        }
        let mut editor = crate::rigging_edit::SkeletonEditor::default();
        if self.authored_seed.is_some() {
            // Arbitrary authored names do not prove bilateral anatomy.
            editor.mirror = false;
        }
        editor.capture_rest(&self.preview)?;
        self.editor = Some(editor);
        Ok(())
    }
    /// Return from bound/weight inspection to the same edited skeleton.
    /// A later bind deliberately recomputes automatic weights; source geometry,
    /// local joint edits and their history are retained intact.
    pub fn return_to_edit(&mut self) -> Result<(), String> {
        if !self.bound || self.editor.is_none() {
            return Err("Return to Edit Skeleton requires a bound editable model".into());
        }
        let root = self.authored_seed.as_ref().map(|seed| seed.root_slot).unwrap_or_else(||
            self.preview.joint_names.iter().position(|v| v == "root").unwrap_or(0));
        let root = u16::try_from(root).map_err(|_| "Reference joint limit")?;
        for v in &mut self.preview.vertices {
            v.joints = [root, 0, 0, 0];
            v.weights = [1., 0., 0., 0.];
        }
        self.bound = false;
        self.weight_editor = None;
        Ok(())
    }
    /// Installed Back to Load Skeleton refreshes the reference template while
    /// retaining the accepted model alignment and current family/hand/scale.
    pub fn return_to_alignment(&mut self, assets: &Assets) -> Result<(), String> {
        if self.bound || self.editor.is_none() {
            return Err("Return to alignment requires Edit Skeleton".into());
        }
        if self.authored_seed.is_some() {
            return self.restore_authored_seed();
        }
        let mut next = Self::prepare_source(
            assets,
            self.model.clone(),
            self.family,
            self.reference_id.clone(),
            self.template_scale_override,
            None,
        )?;
        next.update_geometry(self.geometry_transform, self.model_position)?;
        crate::rigging_edit::apply_hand_preset(&mut next.preview, self.hand_type)?;
        next.hand_type = self.hand_type;
        *self = next;
        Ok(())
    }
    pub fn edit_bone(
        &mut self,
        joint: usize,
        mode: crate::rigging_edit::EditMode,
        values: &[f64],
    ) -> Result<(), String> {
        if self.bound {
            return Err("Bound model cannot be edited".into());
        }
        if self.authored_seed.is_some() && self.editor.as_ref().is_some_and(|e| e.mirror) {
            return Err("Authored seed requires explicit non-mirrored joint edits; name-only mirror is not qualified".into());
        }
        self.editor
            .as_mut()
            .ok_or("Enter Edit Skeleton first")?
            .edit(&mut self.preview, joint, mode, values)
    }
    pub fn edit_history(&mut self, redo: bool) -> Result<(), String> {
        if self.bound {
            return Err("Bound model cannot be edited".into());
        }
        self.editor
            .as_mut()
            .ok_or("Enter Edit Skeleton first")?
            .history(&mut self.preview, redo)
    }
    pub fn model_bounds(&self) -> [[f64; 3]; 2] {
        self.working_bounds
    }
    fn bounds_for(mesh: &MeshData) -> [[f64; 3]; 2] {
        let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for p in &mesh.positions {
            for i in 0..3 {
                bounds[0][i] = bounds[0][i].min(p[i]);
                bounds[1][i] = bounds[1][i].max(p[i]);
            }
        }
        bounds
    }
    /// Installed Create mutates flattened geometry by 90 degrees about its
    /// origin; group translation is absolute and is unaffected by rotation.
    /// Keep a single source-derived working transform for preview, bind and export.
    pub fn transform_model(&mut self, action: ModelTransform) -> Result<(), String> {
        if self.bound || self.editor.is_some() {
            return Err("Model transform requires idle model alignment".into());
        }
        if self.authored_seed.is_some() {
            return Err("Geometry-only alignment would detach the authored seed; joint/geometry coordinated alignment requires separate qualification".into());
        }
        let mut transform = self.geometry_transform;
        let mut position = self.model_position;
        match action {
            ModelTransform::Translate(p) => {
                if p.iter().any(|v| !v.is_finite() || v.abs() > 1000.) {
                    return Err("Model position must be finite within ±1000".into());
                }
                position = p;
            }
            ModelTransform::RotateX => {
                transform =
                    Affine64([1., 0., 0., 0., 0., 1., 0., -1., 0., 0., 0., 0.]).compose(transform)
            }
            ModelTransform::RotateY => {
                transform =
                    Affine64([0., 0., -1., 0., 1., 0., 1., 0., 0., 0., 0., 0.]).compose(transform)
            }
            ModelTransform::RotateZ => {
                transform =
                    Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]).compose(transform)
            }
            ModelTransform::AlignFloor => {
                let min_y = self.model_bounds()[0][1];
                if !min_y.is_finite() {
                    return Err("Invalid model bounds".into());
                }
                transform = Affine64::translation([0., position[1] - min_y, 0.]).compose(transform);
                position[1] = 0.;
            }
            ModelTransform::Reset => {
                transform = Affine64::IDENTITY;
                position = [0.; 3];
            }
        }
        self.update_geometry(transform, position)
    }
    fn update_geometry(&mut self, transform: Affine64, position: [f64; 3]) -> Result<(), String> {
        let world = Affine64::translation(position).compose(transform);
        let mut mesh = (*self.source_mesh).clone();
        let mut preview = self.preview.clone();
        if mesh.positions.len() != preview.vertices.len() {
            return Err("Source rig geometry mismatch".into());
        }
        // Restore source tangents and materials before applying any new
        // geometry transform: no cumulative skin or shading drift on reset.
        self.surfaces.apply(&mut preview)?;
        self.surfaces.apply_static_morph_mesh(&mut mesh)?;
        self.surfaces.apply_static_morph_tangents(&mut preview)?;
        for (i, v) in preview.vertices.iter_mut().enumerate() {
            mesh.positions[i] = world.transform_point(mesh.positions[i]);
            mesh.normals[i] = transform.transform_vector(mesh.normals[i]);
            v.position = vec3(mesh.positions[i])?;
            v.normal = vec3(mesh.normals[i])?;
            if v.tangent[3] != 0. {
                let t = vec3(transform.transform_vector([
                    v.tangent[0] as f64,
                    v.tangent[1] as f64,
                    v.tangent[2] as f64,
                ]))?;
                v.tangent = [t[0], t[1], t[2], v.tangent[3]];
            }
        }
        self.working_bounds = Self::bounds_for(&mesh);
        self.mesh = Arc::new(mesh);
        self.preview = preview;
        self.geometry_transform = transform;
        self.model_position = position;
        Ok(())
    }
    fn prepare_source(
        assets: &Assets,
        model: Arc<ImportedModel>,
        family: SkeletonType,
        reference_id: Option<String>,
        template_scale_override: Option<f64>,
        fit_bounds_override: Option<[[f64; 3]; 2]>,
    ) -> Result<Self, String> {
        if model.stats.skins > 0 && reference_id.is_none() {
            return Err(
                "Model already has an authored skin. Use Your Rigged Model to preserve it, or enable Remove existing rig (re-rig private GLB/glTF copy) and import again".into(),
            );
        }
        if reference_id.is_some() && model.stats.animations > 0 {
            return Err("Bundled reference unexpectedly contains authored animation".into());
        }
        let source_mesh = Arc::new(model.geometry_preview()?);
        let surfaces = crate::native_materials::SurfacePlan::from_model(&model, None)?;
        let mut evaluated = (*source_mesh).clone();
        surfaces.apply_static_morph_mesh(&mut evaluated)?;
        let mesh = Arc::new(evaluated);
        let entry = assets
            .catalog
            .by_skeleton_type(family)
            .ok_or("Unknown reference skeleton")?;
        let mut preview =
            SkinnedRig::load(&assets.path(&entry.model_file)?, None).map_err(|e| e.to_string())?;
        let world = preview
            .inverse_bind
            .iter()
            .map(|m| affine(*m).inverse().ok_or("Singular template bind"))
            .collect::<Result<Vec<_>, _>>()?;
        let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for matrix in &world {
            let p = matrix.transform_point([0.; 3]);
            for i in 0..3 {
                bounds[0][i] = bounds[0][i].min(p[i]);
                bounds[1][i] = bounds[1][i].max(p[i]);
            }
        }
        let src = fit_bounds_override.unwrap_or_else(|| {
            if surfaces.has_active_morph_defaults() {
                Self::bounds_for(&mesh)
            } else {
                model.stats.bounds
            }
        });
        if src.iter().flatten().any(|v| !v.is_finite()) || (0..3).any(|i| src[0][i] > src[1][i]) {
            return Err("Invalid current aligned geometry bounds".into());
        }
        let a = (0..3)
            .map(|i| bounds[1][i] - bounds[0][i])
            .fold(0., f64::max);
        let b = (0..3).map(|i| src[1][i] - src[0][i]).fold(0., f64::max);
        if !a.is_finite() || !b.is_finite() || a <= 0. || b <= 0. {
            return Err("Invalid template/model dimensions".into());
        }
        // Preserve the currently qualified automatic fit on first import.
        // Installed Create starts its absolute multiplier at 1.0; the owner
        // can now set exactly 0.10–2.00/reset to 1.0 while retaining this
        // native fitted anchor. Initial normalization parity is separate.
        let auto_scale = b / a;
        let mut offset: [f64; 3] = std::array::from_fn(|i| {
            (src[0][i] + src[1][i]) * 0.5 - auto_scale * (bounds[0][i] + bounds[1][i]) * 0.5
        });
        offset[1] = src[0][1] - auto_scale * bounds[0][1];
        let scale = template_scale_override.unwrap_or(auto_scale);
        let fit = Affine64([
            scale, 0., 0., 0., scale, 0., 0., 0., scale, offset[0], offset[1], offset[2],
        ]);
        let children = preview
            .nodes
            .iter()
            .flat_map(|n| n.children.iter())
            .copied()
            .collect::<std::collections::HashSet<_>>();
        for (i, node) in preview.nodes.iter_mut().enumerate() {
            if !children.contains(&i) {
                let t = fit.transform_point(node.translation.map(f64::from));
                node.translation = vec3(t)?;
                node.scale = vec3(node.scale.map(|x| f64::from(x) * scale))?;
            }
        }
        for (i, world) in world.iter().enumerate() {
            let inv = fit
                .compose(*world)
                .inverse()
                .ok_or("Singular fitted bind")?;
            let m = matrix(inv);
            let mut out = [0f32; 16];
            for (i, v) in m.into_iter().enumerate() {
                out[i] = finite32(v)?;
            }
            preview.inverse_bind[i] = Mat4::from_array(out);
        }
        let root = preview
            .joint_names
            .iter()
            .position(|v| v == "root")
            .unwrap_or(0);
        let root = u16::try_from(root).map_err(|_| "Reference joint limit")?;
        let mut vertices = Vec::with_capacity(mesh.positions.len());
        for (&p, &n) in mesh.positions.iter().zip(&mesh.normals) {
            vertices.push(Vertex {
                position: vec3(p)?,
                normal: vec3(n)?,
                joints: [root, 0, 0, 0],
                weights: [1., 0., 0., 0.],
                tex_coord: [0.; 2],
                pbr_uv: [[0.; 2]; 6],
                tangent: [0.; 4],
                color: [1.; 4],
            });
        }
        preview.vertices = vertices;
        preview.indices = mesh.triangles.iter().flatten().copied().collect();
        preview.primitive_count = 1;
        preview.mesh_count = 1;
        surfaces.apply(&mut preview)?;
        surfaces.apply_static_morph_tangents(&mut preview)?;
        preview.animation = None;
        Ok(Self {
            model,
            working_bounds: Self::bounds_for(&mesh),
            source_mesh,
            mesh,
            geometry_transform: Affine64::IDENTITY,
            model_position: [0.; 3],
            template_scale_override,
            editor: None,
            hand_type: HandSkeletonType::AllFingers,
            weight_editor: None,
            family,
            preview,
            bound: false,
            tracking_name: entry.position_tracking_bone_name.clone(),
            fitted_scale: scale,
            reference_id,
            surfaces: Arc::new(surfaces),
            authored_seed: None,
        })
    }
    pub fn bind_with_weights(&mut self, open: bool) -> Result<(), String> {
        if self.bound {
            return Err("Already bound".into());
        }
        if open && self.mesh.positions.len() > 100_000 {
            return Err("Weight editor is limited to 100000 vertices".into());
        }
        self.bind()?;
        if open {
            self.weight_editor = Some(crate::rigging_weights::WeightEditor::new(
                &self.preview,
                &self.tracking_name,
            )?);
        }
        Ok(())
    }
    pub fn finish_weights(&mut self) -> Result<(), String> {
        if self.weight_editor.is_none() || !self.bound {
            return Err("No active bound weight inspection".into());
        }
        crate::rigging_weights::WeightEditor::validate(&self.preview)?;
        self.weight_editor = None;
        Ok(())
    }
    pub fn bind(&mut self) -> Result<(), String> {
        if self.authored_seed.is_some() {
            return Err("Explicitly rebind imported weights for this authored seed; generic new weight generation is not the template-family solver".into());
        }
        let rig = &self.preview;
        let index = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| (n, i))
            .collect::<HashMap<_, _>>();
        let parents = rig
            .nodes
            .iter()
            .enumerate()
            .flat_map(|(i, n)| n.children.iter().map(move |&c| (c, i)))
            .collect::<HashMap<_, _>>();
        let children = rig
            .joint_nodes
            .iter()
            .map(|&n| {
                rig.nodes[n]
                    .children
                    .iter()
                    .filter_map(|c| index.get(c).copied())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let matrices = rig
            .inverse_bind
            .iter()
            .map(|m| affine(*m).inverse().ok_or("Invalid fitted joint world"))
            .collect::<Result<Vec<_>, _>>()?;
        let observed = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| WorldBone {
                name: &rig.joint_names[i],
                matrix_world: matrix(matrices[i]),
                parent_joint: parents.get(&n).and_then(|p| index.get(p)).copied(),
                has_bone_parent: parents.get(&n).is_some_and(|p| index.contains_key(p)),
                bone_children: &children[i],
                child_count: rig.nodes[n].children.len(),
            })
            .collect::<Vec<_>>();
        let (midpoints, median) =
            median_inputs(&observed).map_err(|e| format!("Bone midpoint: {e:?}"))?;
        let (_, origin) = tracking_origin(&median, &self.tracking_name)
            .map_err(|e| format!("Tracking bone: {e:?}"))?;
        let tracking = tracking_distance(origin, down_hit(&self.mesh, origin))
            .map_err(|e| format!("Tracking ray: {e:?}"))?;
        let snapshots = observed
            .iter()
            .zip(&midpoints)
            .map(|(o, m)| ExtremityBoneSnapshot {
                name: o.name.to_string(),
                world_position: m.world_position,
                parent_joint: o.parent_joint,
                has_bone_parent: o.has_bone_parent,
                bone_children: o.bone_children.to_vec(),
                child_count: o.child_count,
            })
            .collect::<Vec<_>>();
        let cache = midpoints
            .iter()
            .map(|m| MedianCacheEntry {
                median: m.median,
                excluded: m.excluded,
            })
            .collect::<Vec<_>>();
        let inputs = SkinningPipelineInput {
            bones: &snapshots,
            median_cache: &cache,
            positions: &self.mesh.positions,
            triangles: Triangles::Indexed(&rig.indices),
            rig: median_rig(self.family)?,
            tracking_distance: tracking,
            head_plane: None,
            budget: SmootherBudget {
                adjacency: AdjacencyBudget {
                    max_vertices: 1_000_000,
                    max_triangles: 333_333,
                    max_directed_edges: 6_000_000,
                },
                max_operations: 80_000_000,
            },
            max_median_candidates: 150_000_000,
        };
        let weights = calculate_skinning_pipeline_rows(inputs, None)
            .map_err(|e| format!("Native bind solver: {e:?}"))?;
        if weights.len() != self.preview.vertices.len() {
            return Err("Native skin solver row mismatch".into());
        }
        let mut rows = Vec::with_capacity(weights.len());
        for row in weights {
            let joints = row.joints.map(u16::try_from);
            let [Ok(a), Ok(b), Ok(c), Ok(d)] = joints else {
                return Err("Skin joint index overflow".into());
            };
            let w = row.weights.map(|x| x as f32);
            if w.iter().any(|v| !v.is_finite() || *v < 0.) {
                return Err("Invalid native weight".into());
            }
            rows.push(([a, b, c, d], w));
        }
        for (v, (j, w)) in self.preview.vertices.iter_mut().zip(rows) {
            v.joints = j;
            v.weights = w;
        }
        self.bound = true;
        Ok(())
    }
}
/// Explicit geometry + skin export (not a full material-preserving format
/// roundtrip). The UI labels this distinctly. The owned imported source never
/// changes. Encode actual fitted hierarchy and weights without fabricating
/// inverse binds or embedding the original reference model's geometry.
impl RiggingDraft {
    pub fn export_geometry_skin(&self) -> Result<Vec<u8>, String> {
        if !self.bound {
            return Err("Bind the actual model before exporting".into());
        }
        geometry_skin_glb(&self.preview)
    }
    pub fn export_full_skin(&self) -> Result<Vec<u8>, String> {
        if !self.bound {
            return Err("Bind the actual model before exporting".into());
        }
        let geometry = if self.surfaces.has_active_morph_defaults() {
            // Working weights were calculated on the visible shape. Preserve
            // those weights but serialize the *unmorphed* base so the authored
            // default isn't applied twice by external engines.
            let mut base = self.preview.clone();
            if base.vertices.len() != self.source_mesh.positions.len()
                || base.vertices.len() != self.source_mesh.normals.len()
            {
                return Err("Source morph basis extent".into());
            }
            let world = Affine64::translation(self.model_position).compose(self.geometry_transform);
            for (i, v) in base.vertices.iter_mut().enumerate() {
                v.position = vec3(world.transform_point(self.source_mesh.positions[i]))?;
                v.normal = vec3(
                    self.geometry_transform
                        .transform_vector(self.source_mesh.normals[i]),
                )?;
            }
            geometry_skin_glb(&base)?
        } else {
            self.export_geometry_skin()?
        };
        let full = self
            .surfaces
            .append_to_rigged_glb_with_tangent_transform(&geometry, self.geometry_transform)?;
        crate::source_animation::append_new_skin_source_morphs(&self.model, full)
    }
}
/// Encode the actual working skeleton and weighted geometry. Source material
/// augmentation is a separate byte-preserving stage.
pub(crate) fn geometry_skin_glb(rig: &SkinnedRig) -> Result<Vec<u8>, String> {
    geometry_skin_glb_with_attachment(rig, None)
}
/// A source FBX skin contains mesh-local corners and geometry-to-joint bind
/// matrices, not world-flattened newly rigged geometry. Preserve its mesh
/// node, original ancestry and separate geometry attachment in the GLB.
pub(crate) fn geometry_skin_glb_with_attachment(
    rig: &SkinnedRig,
    attachment: Option<(usize, Affine64)>,
) -> Result<Vec<u8>, String> {
    geometry_skin_glb_with_source_map(rig, attachment).map(|(data, _)| data)
}
pub(crate) fn geometry_skin_glb_with_source_map(
    rig: &SkinnedRig,
    attachment: Option<(usize, Affine64)>,
) -> Result<(Vec<u8>, Vec<Option<usize>>), String> {
    use serde_json::{json, Value};
    use std::collections::{BTreeSet, HashMap};
    let mut bin = Vec::<u8>::new();
    let mut views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();
    fn push(
        bin: &mut Vec<u8>,
        views: &mut Vec<Value>,
        accessors: &mut Vec<Value>,
        data: Vec<u8>,
        spec: (&str, u32, usize),
        minmax: Option<([f32; 3], [f32; 3])>,
    ) -> usize {
        let (kind, component, count) = spec;
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let start = bin.len();
        bin.extend_from_slice(&data);
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":start,"byteLength":data.len()}));
        let id = accessors.len();
        let mut a = json!({"bufferView":view,"componentType":component,"count":count,"type":kind});
        if let Some((min, max)) = minmax {
            a["min"] = json!(min);
            a["max"] = json!(max);
        }
        accessors.push(a);
        id
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &rig.vertices {
        for (i, p) in v.position.iter().enumerate() {
            min[i] = min[i].min(*p);
            max[i] = max[i].max(*p);
        }
    }
    let n = rig.vertices.len();
    let p = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.vertices
            .iter()
            .flat_map(|v| v.position)
            .flat_map(f32::to_le_bytes)
            .collect(),
        ("VEC3", 5126, n),
        Some((min, max)),
    );
    let normals = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.vertices
            .iter()
            .flat_map(|v| v.normal)
            .flat_map(f32::to_le_bytes)
            .collect(),
        ("VEC3", 5126, n),
        None,
    );
    let joints = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.vertices
            .iter()
            .flat_map(|v| v.joints)
            .flat_map(u16::to_le_bytes)
            .collect(),
        ("VEC4", 5123, n),
        None,
    );
    let weights = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.vertices
            .iter()
            .flat_map(|v| v.weights)
            .flat_map(f32::to_le_bytes)
            .collect(),
        ("VEC4", 5126, n),
        None,
    );
    let indices = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.indices
            .iter()
            .copied()
            .flat_map(u32::to_le_bytes)
            .collect(),
        ("SCALAR", 5125, rig.indices.len()),
        None,
    );
    let ibm = push(
        &mut bin,
        &mut views,
        &mut accessors,
        rig.inverse_bind
            .iter()
            .flat_map(|m| m.to_array())
            .flat_map(f32::to_le_bytes)
            .collect(),
        ("MAT4", 5126, rig.inverse_bind.len()),
        None,
    );
    let parent = rig
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| n.children.iter().map(move |&c| (c, i)))
        .collect::<HashMap<_, _>>();
    let mut keep = BTreeSet::new();
    for joint in rig
        .joint_nodes
        .iter()
        .copied()
        .chain(attachment.map(|(node, _)| node))
    {
        if joint >= rig.nodes.len() {
            return Err("Source skin attachment/node outside rig".into());
        }
        let mut current = Some(joint);
        while let Some(i) = current {
            if !keep.insert(i) {
                break;
            }
            current = parent.get(&i).copied();
        }
    }
    let ids = keep
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect::<HashMap<_, _>>();
    let mut roots = Vec::new();
    let mut nodes = Vec::new();
    for &n in &keep {
        let node = &rig.nodes[n];
        let children = node
            .children
            .iter()
            .filter_map(|c| ids.get(c).copied())
            .collect::<Vec<_>>();
        let mut value = json!({"name":node.name,"translation":node.translation,"rotation":node.rotation,"scale":node.scale});
        if !children.is_empty() {
            value["children"] = json!(children);
        }
        if !parent.get(&n).is_some_and(|p| keep.contains(p)) {
            roots.push(ids[&n]);
        }
        nodes.push(value);
    }
    if let Some((source, geometry)) = attachment {
        let index = *ids
            .get(&source)
            .ok_or("Missing retained source mesh node")?;
        if geometry == Affine64::IDENTITY {
            nodes[index]["mesh"] = json!(0);
            nodes[index]["skin"] = json!(0);
        } else {
            if !geometry.finite() || geometry.inverse().is_none() {
                return Err("Invalid source geometry attachment".into());
            }
            let g = geometry.0;
            let child = nodes.len();
            nodes.push(json!({"name":"Rigged model geometry","matrix":[g[0],g[1],g[2],0.,g[3],g[4],g[5],0.,g[6],g[7],g[8],0.,g[9],g[10],g[11],1.],"mesh":0,"skin":0}));
            if nodes[index].get("children").is_none() {
                nodes[index]["children"] = json!([]);
            }
            nodes[index]["children"]
                .as_array_mut()
                .ok_or("Missing source mesh children")?
                .push(json!(child));
        }
    } else {
        roots.push(nodes.len());
        nodes.push(json!({"name":"Rigged model geometry","mesh":0,"skin":0}));
    }
    let joint_ids = rig.joint_nodes.iter().map(|n| ids[n]).collect::<Vec<_>>();
    let doc = json!({"asset":{"version":"2.0","generator":"Mesh2Motion native geometry skin exporter"},"scene":0,"scenes":[{"nodes":roots}],"nodes":nodes,"skins":[{"joints":joint_ids,"inverseBindMatrices":ibm}],"meshes":[{"primitives":[{"attributes":{"POSITION":p,"NORMAL":normals,"JOINTS_0":joints,"WEIGHTS_0":weights},"indices":indices,"material":0}]}],"materials":[{"name":"Geometry workbench neutral","doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":rig.material.base_color_factor,"metallicFactor":0.,"roughnessFactor":1.}}],"buffers":[{"byteLength":bin.len()}],"bufferViews":views,"accessors":accessors});
    let mut j = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let size = 28usize
        .checked_add(j.len())
        .and_then(|v| v.checked_add(bin.len()))
        .ok_or("GLB size overflow")?;
    if size > 64 * 1024 * 1024 {
        return Err("GLB export resource budget exceeded".into());
    }
    let mut out = Vec::with_capacity(size);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((size as u32).to_le_bytes());
    out.extend((j.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(j);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    let source_map = (0..rig.nodes.len()).map(|n| ids.get(&n).copied()).collect();
    Ok((out, source_map))
}


#[cfg(test)]
mod reference_autofit_tests {
    use super::*;
    #[test]
    fn current_alignment_refit_preserves_mesh_and_material_vertex_rows() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        ).unwrap();
        let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        draft.transform_model(ModelTransform::RotateZ).unwrap();
        draft.transform_model(ModelTransform::Translate([0.13, 0.21, -0.07])).unwrap();
        let generation = draft.geometry_review_generation();
        let next = draft.auto_fit_to_working_bounds(&assets).unwrap();
        assert_eq!(next.model_bounds(), draft.model_bounds());
        assert_eq!(next.mesh.positions, draft.mesh.positions);
        assert_eq!(next.mesh.triangles, draft.mesh.triangles);
        assert_eq!(next.mesh.normals, draft.mesh.normals);
        assert_eq!(next.model_position, draft.model_position);
        assert_eq!(next.geometry_transform.0, draft.geometry_transform.0);
        assert_eq!(next.preview.indices, draft.preview.indices);
        for (a, b) in next.preview.vertices.iter().zip(&draft.preview.vertices) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.normal, b.normal);
            assert_eq!(a.tex_coord, b.tex_coord);
            assert_eq!(a.pbr_uv, b.pbr_uv);
            assert_eq!(a.tangent, b.tangent);
            assert_eq!(a.color, b.color);
        }
        assert!(next.preview.inverse_bind.iter().zip(&draft.preview.inverse_bind)
            .any(|(a,b)| a.to_array() != b.to_array()));
        let root_changed = next.preview.nodes.iter().zip(&draft.preview.nodes)
            .any(|(a,b)| a.translation != b.translation || a.scale != b.scale);
        assert!(root_changed);
        assert_ne!(generation, next.geometry_review_generation());
        assert_eq!(next.geometry_review_generation(), next.clone().geometry_review_generation());
        assert!(next.template_scale_override.is_none());
        assert!(!next.bound && next.editor.is_none());
    }
}
