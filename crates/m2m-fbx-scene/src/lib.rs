//! Capability and bind diagnostic for the standalone FBX projection.
//! There is deliberately no full scene conversion: missing node/instance,
//! actual locals and target IDs cannot be replaced with plausible guesses.
//! Affine64 is used for common column-vector arithmetic ONLY; quantities here
//! remain in the codec's observed domain, not the canonical m2m-scene space.
pub mod animation_graph;
pub mod geometry_graph;
pub mod material_graph;
pub mod morph_animation;
pub mod morph_projection;
pub mod node_graph;
pub mod phong_scene;
pub mod primitive_split;
pub mod skin_graph;
pub mod skin_weights;
pub mod source_space;
pub mod source_time;
pub mod static_editor;
pub mod static_import;
pub mod uv_effective;
pub mod uv_graph;
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    MissingCompleteNodeGraph,
    MissingActualNodeLocal,
    MissingMeshAttachmentIdentity,
    MissingClusterTargetIdentity,
    MissingTrackTargetIdentity,
    MissingClusterBlendSemantics,
    UnqualifiedAssociateSemantics,
    MissingSourceSpace,
    UnsupportedInstances,
    UnsupportedMaterialGraph,
    UnsupportedAnimation,
    ParserWarning,
    UnsupportedSourceFeature,
    DerivedPose,
    MissingPose,
    AmbiguousNode,
    MissingParent,
    ParentCycle,
    InvalidAffine,
    InconsistentHierarchy,
    UnresolvedCluster,
    InconsistentBind,
    InvalidGeometry,
    InvalidWeights,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    pub at: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct BoneEvidence {
    /// Existing codec scene-node index, not a synthesized canonical NodeId.
    pub source_node: usize,
    pub source_object_id: Option<i64>,
    pub raw_name: String,
    pub parent_node: Option<usize>,
    pub bind_local: Option<Affine64>,
    pub bind_world: Option<Affine64>,
    /// Difference from composition of projected parent chain (codec domain).
    pub hierarchy_max_difference: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct AncestorEvidence {
    pub source_node: usize,
    pub raw_name: String,
    pub parent_node: Option<usize>,
    pub local: Affine64,
}

/// Numerical inspection only. Cluster target identity is inferred for this
/// diagnostic by unique exact raw name; not admissible editor binding.
#[derive(Debug, Clone)]
pub struct ClusterEvidence {
    pub diagnostic_bone_node: usize,
    pub raw_name: String,
    pub bone_bind_world: Affine64,
    pub geometry_to_bone: Affine64,
}

#[derive(Debug, Clone)]
pub struct MeshBindDiagnostic {
    /// Codec mesh vector index, NOT a source node ID.
    pub mesh_index: usize,
    pub raw_name: String,
    pub mesh_bind_world: Affine64,
    pub cluster_max_difference: f64,
    pub rest_weighted_max_difference: f64,
    clusters: Vec<ClusterEvidence>,
    points: Vec<[f64; 3]>,
    rows: Vec<Vec<(usize, f64)>>,
}

impl MeshBindDiagnostic {
    /// This diagnostic can only originate from the exact independently
    /// qualified Blender bind fixture, not from an arbitrary parsed DTO.
    pub fn clusters(&self) -> &[ClusterEvidence] {
        &self.clusters
    }

    /// Evaluates the explicitly pinned fixture's observed ordinary normalized
    /// LBS with externally supplied world
    /// matrices, in the codec domain. Caller supplies every exact matrix;
    /// no rest fallback, time/default pose or editor animation is guessed.
    /// These samples are diagnostic, NOT a claim the source blend mode is
    /// represented or the whole scene can be imported.
    pub fn weighted_points(
        &self,
        world: &BTreeMap<usize, Affine64>,
    ) -> Result<Vec<[f64; 3]>, IssueKind> {
        let mut palettes = Vec::with_capacity(self.clusters.len());
        for cluster in &self.clusters {
            let m = world
                .get(&cluster.diagnostic_bone_node)
                .copied()
                .ok_or(IssueKind::UnresolvedCluster)?;
            if !m.finite() || m.inverse().is_none() {
                return Err(IssueKind::InvalidAffine);
            }
            palettes.push(m.compose(cluster.geometry_to_bone));
        }
        let mut result = Vec::with_capacity(self.points.len());
        for (point, row) in self.points.iter().zip(&self.rows) {
            let mut out = [0.0; 3];
            for &(slot, weight) in row {
                let p = palettes[slot].transform_point(*point);
                for axis in 0..3 {
                    out[axis] += p[axis] * weight;
                }
            }
            if out.iter().any(|v| !v.is_finite()) {
                return Err(IssueKind::InvalidGeometry);
            }
            result.push(out);
        }
        Ok(result)
    }
}

#[derive(Debug, Clone)]
pub struct CapabilityReport {
    pub issues: Vec<Issue>,
    pub bones: Vec<BoneEvidence>,
    pub ancestors: Vec<AncestorEvidence>,
    pub mesh_bind_diagnostics: Vec<MeshBindDiagnostic>,
}

impl CapabilityReport {
    /// Until the full source projection exists, no editor scene is accepted.
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
}

fn issue(
    issues: &mut Vec<Issue>,
    kind: IssueKind,
    at: impl Into<String>,
    detail: impl Into<String>,
) {
    issues.push(Issue {
        kind,
        at: at.into(),
        detail: detail.into(),
    });
}

fn usable(m: Affine64) -> bool {
    m.finite() && m.inverse().is_some()
}

// Tolerances only for independent numerical diagnostics, never import gates.
const BIND_TOLERANCE: f64 = 1e-5;
const WEIGHT_TOLERANCE: f64 = 1e-6;

fn compose_chain(
    mut id: usize,
    nodes: &BTreeMap<usize, (Option<usize>, Affine64)>,
) -> Result<Affine64, IssueKind> {
    let mut locals = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        if !seen.insert(id) {
            return Err(IssueKind::ParentCycle);
        }
        let (parent, local) = nodes.get(&id).ok_or(IssueKind::MissingParent)?;
        if !usable(*local) {
            return Err(IssueKind::InvalidAffine);
        }
        locals.push(*local);
        match parent {
            Some(p) => id = *p,
            None => break,
        }
    }
    // Identity is solely the mathematical composition unit; never a node.
    let composed = locals
        .into_iter()
        .rev()
        .fold(Affine64::IDENTITY, |world, local| world.compose(local));
    usable(composed)
        .then_some(composed)
        .ok_or(IssueKind::InvalidAffine)
}

/// Read-only audit of any parsed standalone DTO. Always refuses numerical
/// mesh bind diagnostics: projected matrices alone do not authenticate the
/// raw association or link and blend semantics. A preserved associate matrix
/// can change geometry even when projected bone/mesh matrices are unchanged.
/// No file access, material resolution, renderer binding, export or mutation.
pub fn inspect(scene: &fbx::Scene) -> CapabilityReport {
    inspect_impl(scene, false)
}

const BIND_FIXTURE: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
#[derive(Debug)]
pub enum KnownBindError {
    UnapprovedSource,
    Codec(fbx::FbxError),
}
/// A narrowly scoped independent numerical witness. The exact byte equality
/// is checked before loading, and the caller cannot supply a mutable DTO or
/// a different source. This does not qualify generic associate semantics.
pub fn inspect_known_bind_fixture(bytes: &[u8]) -> Result<CapabilityReport, KnownBindError> {
    if bytes != BIND_FIXTURE {
        return Err(KnownBindError::UnapprovedSource);
    }
    let scene = fbx::load(bytes).map_err(KnownBindError::Codec)?;
    Ok(inspect_impl(&scene, true))
}
fn inspect_impl(scene: &fbx::Scene, known_bind_fixture: bool) -> CapabilityReport {
    let mut issues = Vec::new();
    issue(
        &mut issues,
        IssueKind::MissingCompleteNodeGraph,
        "scene",
        "DTO omits complete source node graph/root sets; absence cannot prove roots",
    );
    if scene.source_metadata.is_none() {
        issue(
            &mut issues,
            IssueKind::MissingSourceSpace,
            "scene",
            "source axes/units missing; no defaults accepted",
        );
    }
    if scene.warnings > 0 {
        issue(
            &mut issues,
            IssueKind::ParserWarning,
            "scene",
            format!("{} parser warnings", scene.warnings),
        );
    }
    if scene.unsupported > 0 {
        issue(
            &mut issues,
            IssueKind::UnsupportedSourceFeature,
            "scene",
            format!("{} unsupported reports", scene.unsupported),
        );
    }
    if !scene.stack_errors.is_empty() || !scene.clips.is_empty() {
        issue(&mut issues, IssueKind::UnsupportedAnimation, "scene.clips", "baked stack projection omits interpolation/constant-channel evidence; no editor clips emitted");
    }
    for (ci, clip) in scene.clips.iter().enumerate() {
        for ti in 0..clip.tracks.len() {
            issue(
                &mut issues,
                IssueKind::MissingTrackTargetIdentity,
                format!("clips[{ci}].tracks[{ti}]"),
                "track has node name, not stable source node ID",
            );
        }
    }
    if !scene.materials.is_empty() || !scene.textures.is_empty() {
        issue(
            &mut issues,
            IssueKind::UnsupportedMaterialGraph,
            "scene.materials",
            "no validated source material/texture editor mapping; external references not opened",
        );
    }
    for name in &scene.derived_bind_poses {
        issue(
            &mut issues,
            IssueKind::DerivedPose,
            "scene.bind_poses",
            format!("{name} derived by codec, not file-authored"),
        );
    }
    for name in &scene.pose_gaps {
        issue(
            &mut issues,
            IssueKind::MissingPose,
            "scene.bind_poses",
            name.clone(),
        );
    }
    let mut nodes = BTreeMap::new();
    let mut ambiguous_nodes = BTreeSet::new();
    let mut poses = BTreeMap::new();
    let mut ambiguous_poses = BTreeSet::new();
    for p in &scene.bind_poses {
        if poses
            .insert(p.bone_node, (Affine64(p.to_parent), Affine64(p.to_world)))
            .is_some()
        {
            ambiguous_poses.insert(p.bone_node);
            issue(
                &mut issues,
                IssueKind::AmbiguousNode,
                format!("bind_poses[{}]", p.bone_node),
                "duplicate bind pose for source node",
            );
        }
    }
    let mut ancestors = Vec::new();
    for a in &scene.ancestor_nodes {
        let local = Affine64(a.local);
        if nodes.insert(a.node, (a.parent_node, local)).is_some() {
            ambiguous_nodes.insert(a.node);
        }
        ancestors.push(AncestorEvidence {
            source_node: a.node,
            raw_name: a.name.clone(),
            parent_node: a.parent_node,
            local,
        });
    }
    let mut bones = Vec::new();
    let mut raw_names: BTreeMap<&str, Option<usize>> = BTreeMap::new();
    for (index, bone) in scene.bones.iter().enumerate() {
        let at = format!("bones[{index}]");
        issue(
            &mut issues,
            IssueKind::MissingActualNodeLocal,
            &at,
            "bind pose local is not proven to be actual scene node local",
        );
        if bone.node_indices.len() != 1 {
            raw_names.insert(&bone.name, None);
            issue(
                &mut issues,
                IssueKind::AmbiguousNode,
                &at,
                "bone lacks exactly one source-node instance",
            );
            continue;
        }
        let id = bone.node_indices[0];
        raw_names
            .entry(&bone.name)
            .and_modify(|v| *v = None)
            .or_insert(Some(id));
        let pose = poses
            .get(&id)
            .copied()
            .filter(|_| !ambiguous_poses.contains(&id));
        if let Some((local, _)) = pose {
            if nodes.insert(id, (bone.parent_node, local)).is_some() {
                ambiguous_nodes.insert(id);
            }
        } else {
            issue(
                &mut issues,
                IssueKind::MissingPose,
                &at,
                "no unique explicit/derived bind pose",
            );
        }
        bones.push(BoneEvidence {
            source_node: id,
            source_object_id: bone.source_id,
            raw_name: bone.name.clone(),
            parent_node: bone.parent_node,
            bind_local: pose.map(|p| p.0),
            bind_world: pose.map(|p| p.1),
            hierarchy_max_difference: None,
        });
    }
    for id in &ambiguous_nodes {
        issue(
            &mut issues,
            IssueKind::AmbiguousNode,
            format!("nodes[{id}]"),
            "duplicate projected source node index",
        );
        nodes.remove(id);
    }
    for b in &mut bones {
        let Some(world) = b.bind_world else { continue };
        let at = format!("bones[source_node={}]", b.source_node);
        match compose_chain(b.source_node, &nodes) {
            Ok(projected) if usable(world) => {
                let d = projected.max_abs_difference(world);
                b.hierarchy_max_difference = Some(d);
                if d > BIND_TOLERANCE {
                    issue(
                        &mut issues,
                        IssueKind::InconsistentHierarchy,
                        &at,
                        format!("projected parent chain versus bind-world max deviation {d}"),
                    );
                }
            }
            Ok(_) => issue(
                &mut issues,
                IssueKind::InvalidAffine,
                &at,
                "nonfinite or singular bind-world",
            ),
            Err(kind) => issue(
                &mut issues,
                kind,
                &at,
                "cannot prove projected bind hierarchy",
            ),
        }
    }
    let mut mesh_bind_diagnostics = Vec::new();
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        let at = format!("meshes[{mi}]");
        issue(&mut issues, IssueKind::MissingMeshAttachmentIdentity, &at, "mesh DTO lacks source mesh node identity, parent, actual geometric attachment affine; local transform alone is insufficient");
        if mesh.instance_count != 1 {
            issue(
                &mut issues,
                IssueKind::UnsupportedInstances,
                &at,
                "only one projected mesh instance, no complete instance graph",
            );
        }
        let Some(skin) = &mesh.skin else { continue };
        issue(
            &mut issues,
            IssueKind::MissingClusterTargetIdentity,
            &at,
            "cluster target is raw name instead of exact source node ID",
        );
        issue(
            &mut issues,
            IssueKind::MissingClusterBlendSemantics,
            &at,
            "deformer mode and exact skin attachment semantics absent; numerical LBS only",
        );
        for (ci, c) in skin.clusters.iter().enumerate() {
            issue(&mut issues, IssueKind::UnqualifiedAssociateSemantics, format!("{at}.skin.clusters[{ci}]"),
                format!("source cluster {:?}: raw associate matrix {}; exact source link/blend semantics not evaluated{}",
                    c.source_id, if c.transform_associate_model.is_some() { "present" } else { "absent" },
                    if known_bind_fixture { "; numerical checks restricted to the independently pinned fixture" } else { "; numerical diagnostic refused" }));
        }
        if !known_bind_fixture {
            // Missing association semantics is a whole-mesh refusal. In
            // particular, absence of an associate matrix is not evidence that
            // unrestricted ordinary LBS reproduces the source.
            continue;
        }
        if mesh.instance_count != 1
            || mesh.node_transform.map(Affine64).is_none_or(|m| !usable(m))
            || mesh.vertices.is_empty()
            || mesh.vertices.iter().flatten().any(|v| !v.is_finite())
        {
            issue(
                &mut issues,
                IssueKind::InvalidGeometry,
                &at,
                "mesh lacks one usable transform and finite nonempty point pool",
            );
            continue;
        }
        let result = (|| -> Result<MeshBindDiagnostic, IssueKind> {
            let mut clusters = Vec::new();
            let mut rows = vec![vec![]; mesh.vertices.len()];
            let mut inferred_nodes = BTreeSet::new();
            let mut mesh_bind_world: Option<Affine64> = None;
            let mut maximum = 0.0f64;
            for c in &skin.clusters {
                let id = raw_names
                    .get(c.bone_name.as_str())
                    .copied()
                    .flatten()
                    .ok_or(IssueKind::UnresolvedCluster)?;
                if !inferred_nodes.insert(id) || ambiguous_nodes.contains(&id) {
                    return Err(IssueKind::UnresolvedCluster);
                }
                let b = Affine64(c.bind_to_world);
                let g = Affine64(c.geometry_to_bone);
                if !usable(b) || !usable(g) {
                    return Err(IssueKind::InvalidAffine);
                }
                let pose = poses
                    .get(&id)
                    .filter(|_| !ambiguous_poses.contains(&id))
                    .ok_or(IssueKind::MissingPose)?;
                if b.max_abs_difference(pose.1) > BIND_TOLERANCE {
                    return Err(IssueKind::InconsistentBind);
                }
                let m = b.compose(g);
                if !usable(m) {
                    return Err(IssueKind::InvalidAffine);
                }
                if let Some(prior) = mesh_bind_world {
                    maximum = maximum.max(prior.max_abs_difference(m));
                    if maximum > BIND_TOLERANCE {
                        return Err(IssueKind::InconsistentBind);
                    }
                } else {
                    mesh_bind_world = Some(m);
                }
                if c.vertices.len() != c.weights.len() {
                    return Err(IssueKind::InvalidWeights);
                }
                let mut seen = BTreeSet::new();
                for (&point, &weight) in c.vertices.iter().zip(&c.weights) {
                    if !seen.insert(point) || !weight.is_finite() || !(0.0..=1.0).contains(&weight)
                    {
                        return Err(IssueKind::InvalidWeights);
                    }
                    rows.get_mut(point as usize)
                        .ok_or(IssueKind::InvalidWeights)?
                        .push((clusters.len(), weight));
                }
                clusters.push(ClusterEvidence {
                    diagnostic_bone_node: id,
                    raw_name: c.bone_name.clone(),
                    bone_bind_world: b,
                    geometry_to_bone: g,
                });
            }
            if rows.iter().any(|row| {
                row.is_empty()
                    || (row.iter().map(|(_, w)| w).sum::<f64>() - 1.0).abs() > WEIGHT_TOLERANCE
            }) {
                return Err(IssueKind::InvalidWeights);
            }
            let bind = mesh_bind_world.ok_or(IssueKind::MissingPose)?;
            let points: Vec<_> = mesh.vertices.iter().map(|p| p.map(f64::from)).collect();
            let worlds = clusters
                .iter()
                .map(|c| (c.diagnostic_bone_node, c.bone_bind_world))
                .collect();
            let mut diagnostic = MeshBindDiagnostic {
                mesh_index: mi,
                raw_name: mesh.name.clone(),
                mesh_bind_world: bind,
                cluster_max_difference: maximum,
                rest_weighted_max_difference: 0.0,
                clusters,
                points,
                rows,
            };
            let weighted = diagnostic.weighted_points(&worlds)?;
            let max = weighted
                .iter()
                .zip(&diagnostic.points)
                .flat_map(|(p, q)| {
                    let exact = bind.transform_point(*q);
                    (0..3).map(move |axis| (p[axis] - exact[axis]).abs())
                })
                .fold(0.0f64, f64::max);
            if !max.is_finite() || max > BIND_TOLERANCE {
                return Err(IssueKind::InconsistentBind);
            }
            diagnostic.rest_weighted_max_difference = max;
            Ok(diagnostic)
        })();
        match result {
            Ok(diagnostic) => mesh_bind_diagnostics.push(diagnostic),
            Err(kind) => issue(
                &mut issues,
                kind,
                &at,
                "cannot independently evaluate consistent normalized weighted bind geometry",
            ),
        }
    }
    CapabilityReport {
        issues,
        bones,
        ancestors,
        mesh_bind_diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_fixture_numeric_invariants_still_refuse_mutated_internal_controls() {
        // Private unit controls only; no public API accepts altered DTOs for
        // numerical diagnostics.
        let mut scene = fbx::load(BIND_FIXTURE).unwrap();
        scene.meshes[0].skin.as_mut().unwrap().clusters[0].weights[0] = 0.2;
        let audit = inspect_impl(&scene, true);
        assert!(audit.mesh_bind_diagnostics.is_empty());
        assert!(audit
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::InvalidWeights));
        let mut scene = fbx::load(BIND_FIXTURE).unwrap();
        scene.meshes[0].skin.as_mut().unwrap().clusters[0].geometry_to_bone[9] += 1.0;
        let audit = inspect_impl(&scene, true);
        assert!(audit.mesh_bind_diagnostics.is_empty());
        assert!(audit
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::InconsistentBind));
    }
}
