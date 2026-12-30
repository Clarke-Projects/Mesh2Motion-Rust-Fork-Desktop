//! Read-only NativeRetarget adapter for model-independent chain coverage.
//! Authoritative source geometry and inverse binds are used, not screen-space
//! model vertices, current animation matrices, names, or guessed semantics.
//! One explicitly selected GLB mesh instance at a time; no mixed-space samples.
//! No rig edit, source weight rewrite, automatic region confirmation or physics.
use crate::{import_scene::SourceScene, retarget::NativeRetarget};
use m2m_document::AnimationBone;
use m2m_retarget_map::{
    adaptive_chain::Joint,
    chain_coverage::{self, Options, Placement, RegionEvidence, SupportSample, TailEvidence},
};
use m2m_scene::{Affine64, BindEvidence, NodeId, Primitive, PrimitiveId, ValidatedScene};
use std::collections::{BTreeMap, BTreeSet, HashMap};
const MAX_POINTS: usize = 2_000_000;
const MAX_TRIANGLES: usize = 2_000_000;
const MAX_CONFIRMED_FACES: usize = 250_000;
/// Default source node worlds are not bind evidence. This tolerance is used
/// only for an optional explicit overlay transform witness, never to alter data.
const DEFAULT_WORLD_WITNESS_REL_TOL: f64 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceFace {
    pub primitive: u32,
    pub triangle: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Region {
    /// All selected instance triangles; only explicit chain membership weights
    /// provide support. Always UNVERIFIED, even if a component looks connected.
    SourceWeights,
    /// Host/user explicitly confirms intended surface selection by canonical
    /// source face IDs. Exact shared position-index edge connectivity required.
    /// No implicit weld across coincident positions or primitive borders.
    ConfirmedFaces(Vec<SourceFace>),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// Must be one actual source skinned mesh node in owner's loaded model.
    pub mesh_node: u32,
    /// Ordered stable trusted target bone IDs, parent→child.
    pub path: Vec<String>,
    /// Explicit nonempty subset of path IDs used for area×membership support.
    /// E.g. a user may omit an attaching torso joint. No implicit choice.
    pub support_bones: Vec<String>,
    pub region: Region,
    pub options: Options,
}
#[derive(Clone, Debug, PartialEq)]
pub enum StablePlacement {
    Insert {
        parent: String,
        child: String,
        fraction: f64,
        position: [f64; 3],
    },
    Append {
        original_leaf: String,
        ordinal: usize,
        position: [f64; 3],
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub rig_fingerprint: String,
    pub mesh_node: u32,
    pub mesh: u32,
    pub skin: u32,
    /// All positions/lengths are in the selected mesh's canonical geometry
    /// bind coordinate space (meters), independent of current/default pose.
    pub geometry_bind_space: bool,
    /// Included for symmetry with an explicit future UI overlay: only Some if
    /// *every* source joint world*IBM agrees with selected mesh geometry world.
    /// Otherwise caller must not guess a viewport transform.
    pub bind_to_default_world: Option<Affine64>,
    pub default_world_max_abs_error: f64,
    pub confirmed_connected_region: bool,
    pub source_face_count: usize,
    pub positive_area_face_count: usize,
    pub support_sample_count: usize,
    pub total_selected_area: f64,
    pub membership_roundoff_clamps: usize,
    pub path: Vec<String>,
    pub support_bones: Vec<String>,
    pub segment_lengths: Vec<f64>,
    pub placements: Vec<StablePlacement>,
    pub tail: TailEvidence,
}
fn err(label: &str) -> String {
    format!("Chain coverage: {label}")
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn triangle_area(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Result<f64, String> {
    let u = sub(b, a);
    let v = sub(c, a);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let area = 0.5 * cross[0].hypot(cross[1]).hypot(cross[2]);
    if !area.is_finite() {
        return Err(err("nonfinite triangle area in geometry bind space"));
    }
    Ok(area)
}
fn triangle_points(p: &Primitive, triangle: usize) -> Result<[usize; 3], String> {
    let corners = p
        .triangles
        .get(triangle)
        .ok_or_else(|| err("selected face out of range"))?;
    let mut ids = [0; 3];
    for (out, &corner) in ids.iter_mut().zip(corners) {
        *out = *p
            .corner_to_position
            .get(corner as usize)
            .ok_or_else(|| err("invalid canonical face corner"))? as usize;
        if *out >= p.positions.len() {
            return Err(err("canonical face position out of range"));
        }
    }
    Ok(ids)
}
#[derive(Debug)]
struct Components {
    parent: Vec<usize>,
    size: Vec<usize>,
}
impl Components {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            size: vec![1; n],
        }
    }
    fn root(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }
    fn join(&mut self, a: usize, b: usize) {
        let mut a = self.root(a);
        let mut b = self.root(b);
        if a == b {
            return;
        }
        if self.size[a] < self.size[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[b] = a;
        self.size[a] += self.size[b];
    }
}
/// Source topology proof uses exact undirected POSITION-index edges in a
/// primitive. Shared position only (point contact) does not connect patches,
/// and different primitives have independent position pools. Degenerate faces
/// cannot establish connectivity; reject them in explicitly confirmed regions.
fn verify_connected_faces(faces: &[(SourceFace, [usize; 3])]) -> Result<(), String> {
    if faces.is_empty() || faces.len() > MAX_CONFIRMED_FACES {
        return Err(err("confirmed face selection empty or over budget"));
    }
    let mut components = Components::new(faces.len());
    let mut edges = HashMap::<(u32, usize, usize), usize>::new();
    for (i, (face, tri)) in faces.iter().enumerate() {
        if tri[0] == tri[1] || tri[0] == tri[2] || tri[1] == tri[2] {
            return Err(err("degenerate selected face cannot prove connectivity"));
        }
        for k in 0..3 {
            let a = tri[k];
            let b = tri[(k + 1) % 3];
            let key = (face.primitive, a.min(b), a.max(b));
            if let Some(&j) = edges.get(&key) {
                components.join(i, j);
            } else {
                edges.insert(key, i);
            }
        }
    }
    let base = components.root(0);
    if (1..faces.len()).any(|i| components.root(i) != base) {
        return Err(err("selected faces are not one edge-connected source region; separate components or primitive seams need explicit review"));
    }
    Ok(())
}
/// Cache direct skin support in trusted joint order. Only one complete
/// ordinary glTF binding is qualified: never combine unlike bind spaces.
/// Static authored default morph positions share the face diagnostic's exact
/// corner-to-position area convention. No model data is changed.
pub(super) fn direct_joint_support(
    model: &crate::import_scene::ImportedModel,
    joint_nodes: &[usize],
) -> Result<Vec<f64>, String> {
    joint_support(model, joint_nodes, None)
}

/// Exact subset of the same direct joint-support evidence, from explicitly
/// selected stable raw face ordinals of a single source primitive. No
/// inferred color/material selection or connected-component expansion.
pub(crate) fn region_joint_support(
    model: &crate::import_scene::ImportedModel,
    joint_nodes: &[usize],
    mesh_node: usize,
    primitive: usize,
    faces: &[usize],
) -> Result<Vec<f64>, String> {
    let selected = faces.iter().copied().collect::<BTreeSet<_>>();
    if selected.is_empty() || selected.len() != faces.len() || selected.len() > MAX_CONFIRMED_FACES {
        return Err(err("invalid explicit face selection"));
    }
    joint_support(model, joint_nodes, Some((mesh_node, primitive, &selected)))
}
fn joint_support(
    model: &crate::import_scene::ImportedModel,
    joint_nodes: &[usize],
    region: Option<(usize, usize, &BTreeSet<usize>)>,
) -> Result<Vec<f64>, String> {
    let SourceScene::Glb(scene) = &model.source else {
        return Err(err("direct joint support requires ordinary canonical glTF"));
    };
    let s = scene.scene();
    let mut instances = s.nodes.iter().enumerate().filter_map(|(i, n)| {
        n.instance.as_ref().and_then(|inst| {
            inst.binding.map(|b| (i, inst, &s.bindings[b.index()]))
        })
    });
    let (ni, inst, binding) = instances.next().ok_or_else(|| err("no source skin instance"))?;
    if instances.next().is_some() {
        return Err(err("multiple source skin instances require separate support review"));
    }
    let skin = &s.skins[binding.skin.index()];
    if inst.geometry_to_node != Affine64::IDENTITY
        || binding.mesh != inst.mesh
        || !binding.deformation.is_linear_normalized()
        || !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette)
        || skin.inverse_bind_palette.as_ref().is_none_or(|p| p.len() != skin.joints.len())
        || joint_nodes.len() != skin.joints.len()
        || joint_nodes.is_empty()
    {
        return Err(err("ordinary complete inverse-bind geometry not qualified"));
    }
    let by_node = joint_nodes.iter().enumerate()
        .map(|(i, &n)| (n, i)).collect::<BTreeMap<_,_>>();
    let slots = skin.joints.iter()
        .map(|n| by_node.get(&n.index()).copied().ok_or_else(|| err("trusted source node membership mismatch")))
        .collect::<Result<Vec<_>, _>>()?;
    if slots.iter().copied().collect::<BTreeSet<_>>().len() != joint_nodes.len() {
        return Err(err("ambiguous trusted joint palette"));
    }
    let node_id = NodeId::new(u32::try_from(ni).map_err(|_| err("node index overflow"))?);
    if let Some((node, primitive, faces)) = region {
        if node != ni || !s.meshes[inst.mesh.index()].primitives.iter().any(|p| p.index() == primitive)
            || faces.iter().any(|&f| f >= s.primitives[primitive].triangles.len())
        {
            return Err(err("explicit source face scope mismatch"));
        }
    }
    let mut out = vec![0.0; joint_nodes.len()];
    let (mut points, mut triangles, mut lanes) = (0usize, 0usize, 0usize);
    for &pi in &s.meshes[inst.mesh.index()].primitives {
        if region.is_some_and(|(_, selected, _)| selected != pi.index()) {
            continue;
        }
        let p = &s.primitives[pi.index()];
        points = points.checked_add(p.positions.len()).ok_or_else(|| err("point count overflow"))?;
        triangles = triangles.checked_add(p.triangles.len()).ok_or_else(|| err("triangle count overflow"))?;
        if points > MAX_POINTS || triangles > MAX_TRIANGLES {
            return Err(err("direct joint support exceeds area budget"));
        }
        let influences = binding.influences.iter().find(|r| r.primitive == pi)
            .ok_or_else(|| err("source influence rows absent"))?;
        if influences.rows.len() != p.positions.len() {
            return Err(err("influence/position mismatch"));
        }
        let position = (0..p.positions.len()).map(|i|
            scene.morph_point(node_id, pi, i).map_err(|e| err(&e.to_string()))
        ).collect::<Result<Vec<_>,_>>()?;
        let mut area = vec![0.0; position.len()];
        for f in 0..p.triangles.len() {
            if region.is_some_and(|(_, _, selected)| !selected.contains(&f)) {
                continue;
            }
            let ids = triangle_points(p, f)?;
            let a = triangle_area(position[ids[0]], position[ids[1]], position[ids[2]])?;
            for i in ids {
                area[i] += a / 3.;
            }
        }
        for (&a, row) in area.iter().zip(&influences.rows) {
            lanes = lanes.checked_add(row.len()).ok_or_else(|| err("influence count overflow"))?;
            if lanes > 16_000_000 {
                return Err(err("direct support influence budget exceeded"));
            }
            if !a.is_finite() {
                return Err(err("nonfinite accumulated point support area"));
            }
            for w in row {
                let i = *slots.get(w.joint_slot as usize).ok_or_else(|| err("influence slot out of range"))?;
                if !w.weight.is_finite() || w.weight < 0. {
                    return Err(err("invalid direct influence weight"));
                }
                out[i] += a * w.weight;
            }
        }
    }
    let total = out.iter().sum::<f64>();
    if !total.is_finite() || total <= 0. {
        return Err(err("no finite positive direct skin support"));
    }
    Ok(out)
}

pub fn analyze(owner: &NativeRetarget, request: &Request) -> Result<Report, String> {
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err(err(
            "only canonical ordinary glTF/GLB binding space is qualified for this diagnostic",
        ));
    };
    analyze_scene(
        scene,
        &owner.target.joint_nodes,
        &owner.trusted.bones,
        &owner.trusted.rig.fingerprint,
        request,
    )
}
fn analyze_scene(
    scene: &ValidatedScene,
    joint_nodes: &[usize],
    bones: &[AnimationBone],
    fingerprint: &str,
    request: &Request,
) -> Result<Report, String> {
    let s = scene.scene();
    let node_id = NodeId::new(request.mesh_node);
    let node = s
        .nodes
        .get(node_id.index())
        .ok_or_else(|| err("unknown selected mesh node"))?;
    let inst = node
        .instance
        .as_ref()
        .ok_or_else(|| err("selected node has no actual mesh instance"))?;
    if inst.geometry_to_node != Affine64::IDENTITY {
        return Err(err(
            "selected geometry attachment is nonidentity; bind-space projection not qualified",
        ));
    }
    let binding_id = inst
        .binding
        .ok_or_else(|| err("selected mesh has no source skin binding"))?;
    let binding = &s.bindings[binding_id.index()];
    if !binding.deformation.is_linear_normalized()
        || !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette)
    {
        return Err(err(
            "selected binding has no qualified ordinary glTF inverse-bind palette",
        ));
    }
    if binding.mesh != inst.mesh {
        return Err(err("selected binding/mesh identity mismatch"));
    }
    let mesh = &s.meshes[inst.mesh.index()];
    let skin = &s.skins[binding.skin.index()];
    let palette = skin.inverse_bind_palette.as_ref().ok_or_else(|| {
        err("source has no inverse-bind evidence; default pose cannot substitute")
    })?;
    if bones.len() != joint_nodes.len()
        || bones.len() != skin.joints.len()
        || palette.len() != skin.joints.len()
        || bones.is_empty()
    {
        return Err(err("selected skin does not represent complete trusted target graph; cross-skin diagnosis is not qualified"));
    }
    let mut source_slots = BTreeMap::new();
    for (slot, j) in skin.joints.iter().enumerate() {
        if source_slots.insert(j.index(), slot).is_some() {
            return Err(err("duplicate selected skin joint node"));
        }
    }
    let mut trusted_ids = BTreeMap::new();
    let mut target_slots = BTreeSet::new();
    for (i, (bone, &source_node)) in bones.iter().zip(joint_nodes).enumerate() {
        if usize::from(bone.index) != i
            || trusted_ids.insert(bone.id.as_str(), i).is_some()
            || !target_slots.insert(source_node)
            || !source_slots.contains_key(&source_node)
        {
            return Err(err(
                "trusted target ID/index and source skin node membership mismatch",
            ));
        }
    }
    let mut graph = Vec::new();
    for (i, (bone, &source_node)) in bones.iter().zip(joint_nodes).enumerate() {
        let parent = bone
            .parent_id
            .as_ref()
            .map(|p| {
                trusted_ids
                    .get(p.as_str())
                    .copied()
                    .ok_or_else(|| err("unknown trusted parent ID"))
            })
            .transpose()?;
        if parent.is_some_and(|p| p >= i) {
            return Err(err("trusted target parent-first order required"));
        }
        // NativeRetarget already establishes these direct parent nodes; keep
        // the adapter's independent source graph proof at the authority edge.
        let source_parent = s.nodes[source_node].parent.map(|p| p.index());
        if let Some(p) = parent {
            if source_parent != Some(joint_nodes[p]) {
                return Err(err(
                    "trusted parent edge differs from canonical source joint parent",
                ));
            }
        } else if source_parent.is_some_and(|p| source_slots.contains_key(&p)) {
            return Err(err("trusted root differs from canonical source joint root"));
        }
        let world_from_geometry = palette[source_slots[&source_node]];
        let geometry_from_joint = world_from_geometry
            .inverse()
            .ok_or_else(|| err("singular source inverse bind"))?;
        graph.push(Joint {
            parent,
            rest_position: geometry_from_joint.transform_point([0.; 3]),
        });
    }
    let path = request
        .path
        .iter()
        .map(|id| {
            trusted_ids
                .get(id.as_str())
                .copied()
                .ok_or_else(|| err("unknown stable path bone ID"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if path.len() < 2
        || path.len() > bones.len()
        || path.windows(2).any(|p| graph[p[1]].parent != Some(p[0]))
    {
        return Err(err("path must be an explicit ordered parent-child chain"));
    }
    let path_slots = path.iter().copied().collect::<BTreeSet<_>>();
    let mut support_source_slots = BTreeSet::new();
    if request.support_bones.is_empty() || request.support_bones.len() > path.len() {
        return Err(err("explicit support bone subset required"));
    }
    for id in &request.support_bones {
        let idx = *trusted_ids
            .get(id.as_str())
            .ok_or_else(|| err("unknown stable support bone ID"))?;
        if !path_slots.contains(&idx)
            || !support_source_slots.insert(source_slots[&joint_nodes[idx]])
        {
            return Err(err("support must be a unique explicit subset of path IDs"));
        }
    }
    // Validate path/options/proposal budget before allocating source geometry.
    chain_coverage::propose(
        &graph,
        &path,
        &[],
        RegionEvidence::Unverified,
        request.options,
    )
    .map_err(|e| err(&format!("planner refused: {e:?}")))?;
    // An optional rest-overlay witness, not a bind inference. Incompatible
    // default poses remain valid bind-local diagnostics but cannot be overlaid.
    let geometry_world = scene
        .geometry_world(node_id)
        .ok_or_else(|| err("default geometry world unavailable"))?;
    let mut max_error = 0_f64;
    let mut world_witness = true;
    for (slot, &joint) in skin.joints.iter().enumerate() {
        let default_joint = scene
            .world(joint)
            .ok_or_else(|| err("default joint world unavailable"))?;
        let observed = default_joint.compose(palette[slot]);
        let error = observed.max_abs_difference(geometry_world);
        if !error.is_finite() {
            return Err(err("nonfinite default-world bind witness"));
        }
        max_error = max_error.max(error);
        world_witness &= observed.0.iter().zip(geometry_world.0).all(|(&a, b)| {
            (a - b).abs() <= DEFAULT_WORLD_WITNESS_REL_TOL * a.abs().max(b.abs()).max(1.)
        });
    }
    // Build an exact sorted face selection. Refuse cross-instance/foreign
    // primitives and duplicate face IDs; there is no position-weld fallback.
    let mesh_primitives = mesh
        .primitives
        .iter()
        .map(|p| p.index())
        .collect::<BTreeSet<_>>();
    let confirmed = matches!(&request.region, Region::ConfirmedFaces(_));
    let mut selected = BTreeMap::<usize, Vec<usize>>::new();
    if let Region::ConfirmedFaces(faces) = &request.region {
        if faces.is_empty() || faces.len() > MAX_CONFIRMED_FACES {
            return Err(err("confirmed face selection empty or over budget"));
        }
        let unique = faces.iter().copied().collect::<BTreeSet<_>>();
        if unique.len() != faces.len() {
            return Err(err("duplicate selected source face"));
        }
        let mut connectivity = Vec::with_capacity(faces.len());
        for face in unique {
            let pi = face.primitive as usize;
            if !mesh_primitives.contains(&pi) {
                return Err(err(
                    "selected face belongs to another mesh/coordinate space",
                ));
            }
            let tri = face.triangle as usize;
            connectivity.push((face, triangle_points(&s.primitives[pi], tri)?));
            selected.entry(pi).or_default().push(tri);
        }
        verify_connected_faces(&connectivity)?;
    } else {
        let mut count = 0usize;
        for &pi in &mesh_primitives {
            let n = s.primitives[pi].triangles.len();
            count = count
                .checked_add(n)
                .ok_or_else(|| err("triangle budget overflow"))?;
            if count > MAX_TRIANGLES {
                return Err(err("selected mesh triangle budget exceeded"));
            }
            selected.insert(pi, (0..n).collect());
        }
    }
    let mut samples = Vec::new();
    let mut total_selected_area = 0.;
    let mut source_face_count = 0usize;
    let mut positive_area_face_count = 0usize;
    let mut membership_roundoff_clamps = 0usize;
    let mut point_budget = 0usize;
    for (pi, triangles) in selected {
        let primitive = &s.primitives[pi];
        point_budget = point_budget
            .checked_add(primitive.positions.len())
            .ok_or_else(|| err("source position budget overflow"))?;
        if point_budget > MAX_POINTS {
            return Err(err("selected source position budget exceeded"));
        }
        let p_id =
            PrimitiveId::new(u32::try_from(pi).map_err(|_| err("source primitive ID overflow"))?);
        let rows = binding
            .influences
            .iter()
            .find(|r| r.primitive == p_id)
            .ok_or_else(|| err("source primitive influence rows absent"))?;
        if rows.rows.len() != primitive.positions.len() {
            return Err(err("source influence/position cardinality mismatch"));
        }
        // Exact static authored default morph shape; do not sample active clip.
        let mut positions = Vec::with_capacity(primitive.positions.len());
        for i in 0..primitive.positions.len() {
            positions.push(
                scene
                    .morph_point(node_id, p_id, i)
                    .map_err(|e| err(&e.to_string()))?,
            );
        }
        let mut area = vec![0.; positions.len()];
        for triangle in triangles {
            source_face_count += 1;
            let ids = triangle_points(primitive, triangle)?;
            let a = triangle_area(positions[ids[0]], positions[ids[1]], positions[ids[2]])?;
            if a == 0. {
                if confirmed {
                    return Err(err(
                        "zero-area confirmed face cannot prove surface support connectivity",
                    ));
                }
                continue;
            }
            positive_area_face_count += 1;
            total_selected_area += a;
            if !total_selected_area.is_finite() {
                return Err(err("source support area overflow"));
            }
            for i in ids {
                area[i] += a / 3.;
            }
        }
        for (i, area) in area.into_iter().enumerate() {
            if area == 0. {
                continue;
            }
            if !area.is_finite() {
                return Err(err("source vertex area overflow"));
            }
            let mut membership = 0.;
            for influence in &rows.rows[i] {
                if support_source_slots.contains(&(influence.joint_slot as usize)) {
                    membership += influence.weight;
                }
            }
            if !membership.is_finite() || membership < 0. {
                return Err(err("nonfinite/negative source membership"));
            }
            // m2m-scene admits normalized sums within 1e-6 from float source.
            // Report only a bounded diagnostic clamp; never modify source rows.
            if membership > 1. {
                if membership > 1. + 1e-6 {
                    return Err(err(
                        "source selected membership exceeds validated normalization tolerance",
                    ));
                }
                membership = 1.;
                membership_roundoff_clamps += 1;
            }
            if membership > 0. {
                samples.push(SupportSample {
                    position: positions[i],
                    area,
                    membership,
                });
            }
        }
    }
    let region = if confirmed {
        RegionEvidence::ConnectedSelection
    } else {
        RegionEvidence::Unverified
    };
    let plan = chain_coverage::propose(&graph, &path, &samples, region, request.options)
        .map_err(|e| err(&format!("planner refused: {e:?}")))?;
    let placements = plan
        .placements
        .into_iter()
        .map(|p| match p {
            Placement::Insert {
                parent,
                child,
                fraction,
                position,
            } => StablePlacement::Insert {
                parent: bones[parent].id.clone(),
                child: bones[child].id.clone(),
                fraction,
                position,
            },
            Placement::Append {
                original_leaf,
                ordinal,
                position,
            } => StablePlacement::Append {
                original_leaf: bones[original_leaf].id.clone(),
                ordinal,
                position,
            },
        })
        .collect();
    Ok(Report {
        rig_fingerprint: fingerprint.to_owned(),
        mesh_node: request.mesh_node,
        mesh: inst.mesh.index() as u32,
        skin: binding.skin.index() as u32,
        geometry_bind_space: true,
        bind_to_default_world: world_witness.then_some(geometry_world),
        default_world_max_abs_error: max_error,
        confirmed_connected_region: confirmed,
        source_face_count,
        positive_area_face_count,
        support_sample_count: samples.len(),
        total_selected_area,
        membership_roundoff_clamps,
        path: request.path.clone(),
        support_bones: request.support_bones.clone(),
        segment_lengths: plan.segment_lengths,
        placements,
        tail: plan.tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(primitive: u32, triangle: u32, points: [usize; 3]) -> (SourceFace, [usize; 3]) {
        (
            SourceFace {
                primitive,
                triangle,
            },
            points,
        )
    }
    #[test]
    fn exact_source_edge_components_do_not_weld_across_primitive_or_point_contact() {
        assert!(verify_connected_faces(&[
            f(7, 0, [0, 1, 2]),
            f(7, 3, [2, 1, 3]),
            f(7, 11, [2, 3, 4])
        ])
        .is_ok());
        assert!(verify_connected_faces(&[f(7, 0, [0, 1, 2]), f(7, 3, [2, 3, 4])]).is_err());
        assert!(verify_connected_faces(&[f(7, 0, [0, 1, 2]), f(8, 3, [2, 1, 3])]).is_err());
        assert!(verify_connected_faces(&[f(7, 0, [0, 0, 2])]).is_err());
    }
    #[test]
    fn independent_triangle_area_not_vertex_count() {
        assert_eq!(
            triangle_area([0., 0., 0.], [2., 0., 0.], [0., 3., 0.]).unwrap(),
            3.
        );
        assert_eq!(
            triangle_area([0., 0., 0.], [2., 0., 0.], [3., 0., 0.]).unwrap(),
            0.
        );
        assert!(triangle_area([f64::MAX, 0., 0.], [-f64::MAX, 0., 0.], [0., 1., 0.]).is_err());
    }
}
