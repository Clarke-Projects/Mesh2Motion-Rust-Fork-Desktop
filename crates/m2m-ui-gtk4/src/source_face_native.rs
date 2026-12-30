//! Verified source face correspondence for native Retarget. This is a
//! prerequisite, not a live pointer route: existing Retarget does not yet
//! publish the matching StaticPrepared accepted editor receipt/serial.
//! Never map a screen hit to a source triangle by guessed vertex order.
use crate::{
    chain_coverage_native::SourceFace, import_scene::SourceScene, retarget::NativeRetarget,
};
use m2m_retarget_map::source_face_region::{Blocked, Face, GrowthPolicy, RegionMesh, Selection};
use m2m_scene::{Affine64, AlphaMode, BindEvidence, NodeId};
use mesh2motion_rust_fork_desktop_wgpu_renderer::Material;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
const MAX_VERTICES: usize = 250_000;
const MAX_TRIANGLES: usize = 250_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceScope {
    pub mesh_node: u32,
    pub primitive: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceTriangle {
    pub scope: SourceScope,
    pub triangle: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrimitiveRange {
    pub scope: SourceScope,
    pub native_vertices: Range<usize>,
    pub native_triangles: Range<usize>,
}
#[derive(Clone, Debug)]
pub struct VerifiedFaceMap {
    source_sha256: String,
    rig_fingerprint: String,
    ranges: Vec<PrimitiveRange>,
    faces: Vec<SourceTriangle>,
    /// Geometry hit only admissible for an ordinary opaque static frame; the
    /// accepted frame and current owner identity are separate live gates.
    opaque_static_materials: bool,
}
impl VerifiedFaceMap {
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    pub fn rig_fingerprint(&self) -> &str {
        &self.rig_fingerprint
    }
    pub fn ranges(&self) -> &[PrimitiveRange] {
        &self.ranges
    }
    pub fn faces(&self) -> &[SourceTriangle] {
        &self.faces
    }
    pub fn source_triangle(&self, native_triangle: usize) -> Option<SourceTriangle> {
        self.faces.get(native_triangle).copied()
    }
    pub fn opaque_static_materials(&self) -> bool {
        self.opaque_static_materials
    }
}
fn err(s: &str) -> String {
    format!("Source face selection: {s}")
}
fn source_digest(owner: &NativeRetarget) -> Result<String, String> {
    Ok(crate::display_adjustment::sha(&crate::import_scene::read(
        owner.model.preview_path(),
        64 * 1024 * 1024,
    )?))
}
fn matrix_to_renderer(a: Affine64) -> [f32; 16] {
    [
        a.0[0] as f32,
        a.0[1] as f32,
        a.0[2] as f32,
        0.,
        a.0[3] as f32,
        a.0[4] as f32,
        a.0[5] as f32,
        0.,
        a.0[6] as f32,
        a.0[7] as f32,
        a.0[8] as f32,
        0.,
        a.0[9] as f32,
        a.0[10] as f32,
        a.0[11] as f32,
        1.,
    ]
}
fn opaque(material: &Material) -> bool {
    material.phong.is_none()
        && material.opaque_layers.is_empty()
        && material.pbr.is_some_and(|p| p.alpha == AlphaMode::Opaque)
}
/// Numeric equality is exact (signed zero is equivalent geometry); no epsilon matching.
/// Prove each primitive's merged vertex and triangle row against the actual
/// target loaded by NativeRetarget. Canonical and native loaders both expand
/// list/strip/fan, but we compare the resulting exact order instead of relying
/// on that fact. A renderer index reorder or different morph result refuses.
pub fn verify(owner: &NativeRetarget) -> Result<VerifiedFaceMap, String> {
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err(err("ordinary canonical contained GLB required"));
    };
    if owner.source_animation.is_some() || owner.target.animation.is_some() {
        return Err(err(
            "dynamic morph/animated source preview not qualified for static face picking",
        ));
    }
    let s = scene.scene();
    let rig = &owner.target;
    if rig.vertices.len() > MAX_VERTICES
        || rig.indices.len() / 3 > MAX_TRIANGLES
        || !rig.indices.len().is_multiple_of(3)
    {
        return Err(err("face correspondence exceeds native selection budget"));
    }
    let mut instances = BTreeMap::new();
    for (node, n) in s.nodes.iter().enumerate() {
        let Some(i) = n.instance.as_ref() else {
            continue;
        };
        let Some(b) = i.binding else {
            continue;
        };
        if i.geometry_to_node != Affine64::IDENTITY {
            return Err(err(
                "nonidentity geometry attachment requires independent correspondence",
            ));
        }
        if instances
            .insert(i.mesh.index(), (node, b.index()))
            .is_some()
        {
            return Err(err(
                "shared source mesh instances require separate native draw provenance",
            ));
        }
    }
    if instances.len() != rig.mesh_count || instances.is_empty() {
        return Err(err("source/native mesh instance count mismatch"));
    }
    let mut ranges = Vec::new();
    let mut faces = Vec::new();
    let mut vb = 0usize;
    let mut tb = 0usize;
    let mut opaque_static = true;
    for (mesh_index, (node, binding_index)) in instances {
        let binding = s
            .bindings
            .get(binding_index)
            .ok_or_else(|| err("source binding missing"))?;
        if binding.mesh.index() != mesh_index
            || !binding.deformation.is_linear_normalized()
            || !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette)
        {
            return Err(err(
                "source binding is not qualified ordinary normalized linear skinning",
            ));
        }
        let skin = &s.skins[binding.skin.index()];
        let palette = skin
            .inverse_bind_palette
            .as_ref()
            .ok_or_else(|| err("source inverse bind palette missing"))?;
        if skin.joints.len() != rig.joint_nodes.len()
            || palette.len() != rig.inverse_bind.len()
            || !skin
                .joints
                .iter()
                .zip(&rig.joint_nodes)
                .all(|(j, &n)| j.index() == n)
        {
            return Err(err("source joint slot/native palette order mismatch"));
        }
        for (&bind, native) in palette.iter().zip(&rig.inverse_bind) {
            if matrix_to_renderer(bind) != native.to_array() {
                return Err(err(
                    "source inverse bind differs from actual target palette",
                ));
            }
        }
        let mesh = &s.meshes[mesh_index];
        for &pid in &mesh.primitives {
            let p = &s.primitives[pid.index()];
            let rows = binding
                .influences
                .iter()
                .find(|r| r.primitive == pid)
                .ok_or_else(|| err("source primitive influence table missing"))?;
            if rows.rows.len() != p.positions.len() {
                return Err(err("source point/row cardinality mismatch"));
            }
            let end_v = vb
                .checked_add(p.positions.len())
                .ok_or_else(|| err("native vertex extent overflow"))?;
            let slice = rig
                .vertices
                .get(vb..end_v)
                .ok_or_else(|| err("native primitive vertex extent mismatch"))?;
            for (i, (v, row)) in slice.iter().zip(&rows.rows).enumerate() {
                let source = scene
                    .morph_point(NodeId::new(node as u32), pid, i)
                    .map_err(|e| err(&e.to_string()))?
                    .map(|x| x as f32);
                if source != v.position {
                    return Err(err(
                        "canonical source point/morph order differs from loaded native vertex",
                    ));
                }
                let expected = row
                    .iter()
                    .map(|w| (w.joint_slot, (w.weight as f32).to_bits()))
                    .collect::<Vec<_>>();
                let actual = v
                    .joints
                    .iter()
                    .zip(v.weights)
                    .filter(|(_, w)| *w != 0.)
                    .map(|(&j, w)| (u32::from(j), w.to_bits()))
                    .collect::<Vec<_>>();
                if expected != actual {
                    return Err(err(
                        "canonical source influence slot/weight differs from loaded native vertex",
                    ));
                }
            }
            let end_t = tb
                .checked_add(p.triangles.len())
                .ok_or_else(|| err("native triangle extent overflow"))?;
            let first = tb
                .checked_mul(3)
                .ok_or_else(|| err("native index extent overflow"))?;
            let end = end_t
                .checked_mul(3)
                .ok_or_else(|| err("native index extent overflow"))?;
            let native = rig
                .indices
                .get(first..end)
                .ok_or_else(|| err("native primitive triangle extent mismatch"))?;
            let material = if rig.material_parts.is_empty() {
                &rig.material
            } else {
                let part = rig
                    .material_parts
                    .get(ranges.len())
                    .ok_or_else(|| err("native material part missing"))?;
                if part.indices != (first..end) {
                    return Err(err(
                        "native material part does not match canonical primitive extent",
                    ));
                }
                &part.material
            };
            let (source_double, source_alpha) =
                p.material.map_or((false, AlphaMode::Opaque), |id| {
                    let m = &s.materials[id.index()];
                    (m.double_sided, m.alpha)
                });
            if material.double_sided != source_double
                || material.pbr.as_ref().map(|p| p.alpha) != Some(source_alpha)
            {
                return Err(err(
                    "native material culling/alpha differs from canonical source primitive",
                ));
            }
            opaque_static &= opaque(material);
            let scope = SourceScope {
                mesh_node: node as u32,
                primitive: pid.index() as u32,
            };
            for (local, (tri, actual)) in p
                .triangles
                .iter()
                .zip(native.as_chunks::<3>().0.iter())
                .enumerate()
            {
                let mut expected = [0u32; 3];
                for (i, &corner) in tri.iter().enumerate() {
                    let point = *p
                        .corner_to_position
                        .get(corner as usize)
                        .ok_or_else(|| err("canonical corner missing"))?
                        as usize;
                    if point >= p.positions.len() {
                        return Err(err("canonical point out of range"));
                    }
                    expected[i] = u32::try_from(vb + point)
                        .map_err(|_| err("native point index overflow"))?;
                }
                if *actual != expected {
                    return Err(err(
                        "exact canonical source triangle/index order differs from native draw",
                    ));
                }
                faces.push(SourceTriangle {
                    scope,
                    triangle: local as u32,
                });
            }
            ranges.push(PrimitiveRange {
                scope,
                native_vertices: vb..end_v,
                native_triangles: tb..end_t,
            });
            vb = end_v;
            tb = end_t;
        }
    }
    if vb != rig.vertices.len()
        || tb != rig.indices.len() / 3
        || ranges.len() != rig.primitive_count
        || (!rig.material_parts.is_empty() && ranges.len() != rig.material_parts.len())
    {
        return Err(err("canonical source/native extent proof incomplete"));
    }
    Ok(VerifiedFaceMap {
        source_sha256: source_digest(owner)?,
        rig_fingerprint: owner.trusted.rig.fingerprint.clone(),
        ranges,
        faces,
        opaque_static_materials: opaque_static,
    })
}
/// Reuses the existing Create brush's actual static posed surface and ray
/// geometry, but only after explicit Retarget live frame authority is wired.
/// A candidate is NOT a GPU raster primitive-ID result: the caller must
/// display/confirm the exact selected source face before using it as a seed.
pub struct StaticPicker {
    map: VerifiedFaceMap,
    surface: crate::rigging_weights::BrushSurface,
    pose: Vec<crate::viewport::EditorBoneFrame>,
}
impl StaticPicker {
    pub fn prepare(owner: &NativeRetarget) -> Result<Self, String> {
        let map = verify(owner)?;
        if !map.opaque_static_materials() {
            return Err(err("nonopaque, displaced or nonordinary material needs a qualified GPU ID picking route"));
        }
        let surface = crate::rigging_weights::BrushSurface::from_bound(&owner.target)?;
        let pose =
            crate::viewport::editor_bone_frames(&owner.target, &owner.target.skin_matrices(0.))?;
        Ok(Self { map, surface, pose })
    }
    pub fn face_map(&self) -> &VerifiedFaceMap {
        &self.map
    }
    /// Caller supplies the *current owner* expected request values/serial
    /// after Observations::editor_frame, not values copied from the candidate
    /// receipt. Refuse mismatched pose, geometry, source or visual overlays.
    fn validate_frame(
        &self,
        owner: &NativeRetarget,
        accepted: &crate::app_state::PageObservation,
        expected: crate::viewport::EditorFrameView,
        serial: u64,
        verify_source_digest: bool,
    ) -> Result<(), String> {
        use crate::viewport::EditorFrameSource;
        if self.map.rig_fingerprint != owner.trusted.rig.fingerprint
            || (verify_source_digest && self.map.source_sha256 != source_digest(owner)?)
            || owner.source_animation.is_some()
            || owner.target.animation.is_some()
        {
            return Err(err("stale or nonstatic source picker identity"));
        }
        let receipt = accepted.render.editor_frame.ok_or_else(|| {
            err("no accepted static editor frame; Retarget must publish exact worker serial")
        })?;
        if !receipt.matches(serial, EditorFrameSource::StaticPrepared, expected)
            || accepted.render.dimensions != expected.dimensions
            || accepted.process_step != "Target skeleton mapping"
            || accepted.active_animation.is_some()
            || accepted.render.bones
            || accepted.render.grid
            || accepted.render.wire
            || accepted.render.author_overlay.is_some()
        {
            return Err(err(
                "current idle static mapping frame with bones/grid/wire/overlays off required",
            ));
        }
        if accepted.render.vertices != owner.target.vertices.len()
            || accepted.render.triangles != self.map.faces.len()
            || accepted.render.bone_names != owner.target.joint_names
        {
            return Err(err("accepted frame topology identity changed"));
        }
        let observed = accepted
            .render
            .editor_bones
            .as_ref()
            .ok_or_else(|| err("accepted static pose missing"))?;
        if observed.len() != self.pose.len()
            || observed.iter().zip(&self.pose).any(|(a, b)| {
                a.world != b.world || a.parent_world != b.parent_world || a.local != b.local
            })
        {
            return Err(err(
                "accepted static pose differs from verified picker surface",
            ));
        }
        Ok(())
    }
    pub fn candidate(&self, owner: &NativeRetarget, accepted: &crate::app_state::PageObservation, expected: crate::viewport::EditorFrameView, serial: u64, pointer: [f64;2]) -> Result<Option<(SourceTriangle,[f64;3])>,String> {
        self.validate_frame(owner,accepted,expected,serial,true)?;
        let hit = crate::rigging_view::rigging_drag::source_face_candidate(
            accepted,
            self.surface.position_rows(),
            &owner.target,
            pointer,
        );
        hit.map(|(ordinal, point)| {
            let source = self
                .map
                .source_triangle(ordinal)
                .ok_or_else(|| err("unproved native triangle ordinal"))?;
            Ok((source, point))
        })
        .transpose()
    }
    /// X-ray annotation only; never used as picking geometry or depth evidence.
    /// Immutable owner job/revision and exact current frame checked by host.
    pub fn outline(&self, owner:&NativeRetarget, accepted:&crate::app_state::PageObservation, expected:crate::viewport::EditorFrameView, draft:&FaceDraft) -> Result<Vec<[[f64;2];2]>,String> {
        let receipt=accepted.render.editor_frame.ok_or_else(||err("missing static frame"))?;
        self.validate_frame(owner,accepted,expected,receipt.serial,false)?;
        if draft.rig_fingerprint!=self.map.rig_fingerprint || draft.source_sha256!=self.map.source_sha256 || draft.triangle_ordinals().len()>1024 {return Err(err("foreign or oversized draft outline"));}
        let range=self.map.ranges.iter().find(|r|r.scope==draft.scope()).ok_or_else(||err("foreign source scope"))?;
        let view=receipt.view_matrix.map(f64::from); let projection=receipt.projection_matrix.map(f64::from);
        let mut lines=Vec::new();
        for &ordinal in draft.triangle_ordinals(){let native=range.native_triangles.start.checked_add(ordinal as usize).ok_or_else(||err("triangle overflow"))?;if !range.native_triangles.contains(&native){return Err(err("foreign source face ordinal"));} let first=native.checked_mul(3).ok_or_else(||err("index overflow"))?;let indices=owner.target.indices.get(first..first+3).ok_or_else(||err("native triangle unavailable"))?;let mut points=[[0.;2];3];let mut visible=true;
            for (i,&j) in indices.iter().enumerate(){let pos=*self.surface.position_rows().get(j as usize).ok_or_else(||err("native position unavailable"))?;let p=m2m_observation_geometry::project_observed_joint(pos,&view,&projection,f64::from(receipt.near),f64::from(receipt.far)).map_err(|e|err(&format!("outline projection: {e:?}")))?;visible &= p.in_frame;points[i]=[p.u,p.v];}
            if visible{lines.extend([[points[0],points[1]],[points[1],points[2]],[points[2],points[0]]]);}
        }
        Ok(lines)
    }
}
/// A single primitive region in canonical source geometry space. Support IDs
/// are explicitly chosen by the user; no weight or material semantics guessed.
/// A region never crosses another primitive/instance as the canonical point
/// indices are independent. The resulting face set is still a draft.
pub fn region_mesh(
    owner: &NativeRetarget,
    map: &VerifiedFaceMap,
    scope: SourceScope,
    support_ids: &[String],
) -> Result<ScopedRegion, String> {
    if map.rig_fingerprint != owner.trusted.rig.fingerprint
        || map.source_sha256 != source_digest(owner)?
        || !map.ranges.iter().any(|r| r.scope == scope)
    {
        return Err(err("stale verified source face map"));
    }
    if support_ids.is_empty() || support_ids.len() > owner.trusted.bones.len() {
        return Err(err("explicit support stable IDs required"));
    }
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err(err("ordinary source required"));
    };
    let s = scene.scene();
    let node = NodeId::new(scope.mesh_node);
    let instance = s.nodes[node.index()]
        .instance
        .as_ref()
        .ok_or_else(|| err("selected source mesh missing"))?;
    let binding = &s.bindings[instance
        .binding
        .ok_or_else(|| err("selected source binding missing"))?
        .index()];
    let pid = m2m_scene::PrimitiveId::new(scope.primitive);
    if !s.meshes[instance.mesh.index()].primitives.contains(&pid) {
        return Err(err("foreign source primitive"));
    }
    let primitive = &s.primitives[pid.index()];
    let rows = binding
        .influences
        .iter()
        .find(|r| r.primitive == pid)
        .ok_or_else(|| err("source influence table missing"))?;
    let skin = &s.skins[binding.skin.index()];
    let mut slots = BTreeSet::new();
    for id in support_ids {
        let index = owner
            .trusted
            .bones
            .iter()
            .position(|b| b.id == *id)
            .ok_or_else(|| err("unknown stable support ID"))?;
        let source_node = *owner
            .target
            .joint_nodes
            .get(index)
            .ok_or_else(|| err("target joint source node missing"))?;
        let slot = skin
            .joints
            .iter()
            .position(|j| j.index() == source_node)
            .ok_or_else(|| err("support joint not in selected source skin"))?;
        if !slots.insert(slot as u32) {
            return Err(err("duplicate exact support ID"));
        }
    }
    let mut membership = Vec::with_capacity(rows.rows.len());
    for row in &rows.rows {
        let value: f64 = row
            .iter()
            .filter(|w| slots.contains(&w.joint_slot))
            .map(|w| w.weight)
            .sum();
        if !(0. ..=1. + 1e-6).contains(&value) {
            return Err(err("invalid selected source weight membership"));
        }
        membership.push(value.min(1.));
    }
    let positions = (0..primitive.positions.len())
        .map(|i| {
            scene
                .morph_point(node, pid, i)
                .map_err(|e| err(&e.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut faces = Vec::with_capacity(primitive.triangles.len());
    for tri in &primitive.triangles {
        let points = tri.map(|c| primitive.corner_to_position[c as usize]);
        let m = points.iter().map(|&i| membership[i as usize]).sum::<f64>() / 3.;
        faces.push(Face {
            positions: points,
            material: primitive.material.map(|id| id.index() as u32),
            membership: Some(m),
        });
    }
    let mesh =
        RegionMesh::new(&positions, faces).map_err(|e| err(&format!("region topology: {e:?}")))?;
    Ok(ScopedRegion {
        scope,
        source_sha256: map.source_sha256.clone(),
        rig_fingerprint: map.rig_fingerprint.clone(),
        mesh,
    })
}
/// Draft cannot be reused with a different source digest, primitive or rig.
pub struct ScopedRegion {
    scope: SourceScope,
    source_sha256: String,
    rig_fingerprint: String,
    mesh: RegionMesh,
}
#[derive(Clone, Debug)]
pub struct FaceDraft {
    scope: SourceScope,
    source_sha256: String,
    rig_fingerprint: String,
    selection: Selection,
}
impl FaceDraft {
    pub fn scope(&self) -> SourceScope {
        self.scope
    }
    pub fn triangle_ordinals(&self) -> &[u32] {
        self.selection.faces()
    }
}
pub struct DraftUpdate {
    pub draft: FaceDraft,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    pub blocked: Blocked,
}
impl ScopedRegion {
    fn wrap(&self, selection: Selection) -> FaceDraft {
        FaceDraft {
            scope: self.scope,
            source_sha256: self.source_sha256.clone(),
            rig_fingerprint: self.rig_fingerprint.clone(),
            selection,
        }
    }
    fn checked<'a>(&self, d: &'a FaceDraft) -> Result<&'a Selection, String> {
        if d.scope != self.scope
            || d.source_sha256 != self.source_sha256
            || d.rig_fingerprint != self.rig_fingerprint
        {
            return Err(err("stale draft source region identity"));
        }
        Ok(&d.selection)
    }
    pub fn seed(&self, source: SourceTriangle) -> Result<FaceDraft, String> {
        if source.scope != self.scope {
            return Err(err("seed belongs to foreign source primitive"));
        }
        self.mesh
            .select(source.triangle, &[source.triangle])
            .map(|s| self.wrap(s))
            .map_err(|e| err(&format!("select seed: {e:?}")))
    }
    pub fn grow(
        &self,
        d: &FaceDraft,
        policy: GrowthPolicy,
        rings: usize,
    ) -> Result<DraftUpdate, String> {
        let u = self
            .mesh
            .grow(self.checked(d)?, policy, rings)
            .map_err(|e| err(&format!("grow: {e:?}")))?;
        Ok(DraftUpdate {
            draft: self.wrap(u.selection),
            added: u.added,
            removed: u.removed,
            blocked: u.blocked,
        })
    }
    pub fn shrink(&self, d: &FaceDraft, rings: usize) -> Result<DraftUpdate, String> {
        let u = self
            .mesh
            .shrink(self.checked(d)?, rings)
            .map_err(|e| err(&format!("shrink: {e:?}")))?;
        Ok(DraftUpdate {
            draft: self.wrap(u.selection),
            added: u.added,
            removed: u.removed,
            blocked: u.blocked,
        })
    }
    pub fn add_face(
        &self,
        d: &FaceDraft,
        face: SourceTriangle,
        policy: GrowthPolicy,
    ) -> Result<FaceDraft, String> {
        if face.scope != self.scope {
            return Err(err("foreign source primitive"));
        }
        self.mesh
            .add_face(self.checked(d)?, face.triangle, policy)
            .map(|s| self.wrap(s))
            .map_err(|e| err(&format!("add face: {e:?}")))
    }
    pub fn remove_face(&self, d: &FaceDraft, face: SourceTriangle) -> Result<FaceDraft, String> {
        if face.scope != self.scope {
            return Err(err("foreign source primitive"));
        }
        self.mesh
            .remove_face(self.checked(d)?, face.triangle)
            .map(|s| self.wrap(s))
            .map_err(|e| err(&format!("remove face: {e:?}")))
    }
    /// Exact source face draft IDs for a subsequent explicitly confirmed
    /// chain coverage review; this function itself never confirms selection.
    pub fn draft_faces(&self, d: &FaceDraft) -> Result<Vec<SourceFace>, String> {
        Ok(self
            .checked(d)?
            .faces()
            .iter()
            .map(|&triangle| SourceFace {
                primitive: self.scope.primitive,
                triangle,
            })
            .collect())
    }
}
