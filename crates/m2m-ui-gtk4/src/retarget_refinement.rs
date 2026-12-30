//! Private, append-only native Retarget refinement transaction.
//! Explicit reviewed connected source faces and stable IDs are authoritative;
//! weight-only diagnostic proposals, Insert placements, inferred region
//! confirmation, stale source/mapping snapshots and automatic edits refuse.
//! Original owner is borrowed throughout; this module exposes no accept or
//! owner swap operation. The host can render the returned new independent
//! NativeRetarget, inspect motion/deformation, or drop it to cancel.
use crate::{
    catalog::{Assets, Clip},
    chain_coverage_native::{self, Region, Report, Request, StablePlacement},
    import_scene::{desktop_glb_limits, SourceScene},
    remix_core::PrivateClip,
    retarget::NativeRetarget,
};
use m2m_glb_scene::{ConfirmedRegion, DistalAppendRequest, DistalJoint, VertexTransfer};
use m2m_retarget_map::{chain_coverage::TailStatus, MappingType};
use m2m_scene::Primitive;
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: usize = 64 * 1024 * 1024;
const MAX_APPEND: usize = 32;
const MAX_SELECTED_ROWS: usize = 200_000;
const MAX_TAKE_SAMPLE_CHANNELS: usize = 100_000;
const POS_TOL: f64 = 1e-6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefinementScope {
    pub source_sha256: String,
    pub target_fingerprint: String,
    pub mapping_sha256: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct DistalReview {
    pub scope: RefinementScope,
    pub request: Request,
    pub report: Report,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedAppend {
    /// Actual one-based ordinal from the reviewed Append placements.
    /// Must select a contiguous nonempty prefix; no skipped intermediate joint.
    pub ordinal: usize,
    pub name: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectedTransfer {
    /// Canonical source primitive ID (not renderer primitive ordinal).
    pub primitive: u32,
    /// Exact source position row occurring in the confirmed face region.
    pub vertex: u32,
    /// One-based selected Append ordinal.
    pub ordinal: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct RefinementReceipt {
    pub scope: RefinementScope,
    pub preview_sha256: String,
    pub appended_nodes: Vec<usize>,
    pub appended_slots: Vec<usize>,
    pub reassigned_rows: usize,
    pub max_bind_position_residual: f64,
    pub max_donor_local_matrix_residual: f64,
    pub previous_mapping_kind: MappingType,
    /// The new rig has a different identity. Only exact previously accepted
    /// correspondence is restored; mapping kind is now explicit Custom.
    pub motion_policy_requires_review: bool,
}
pub struct DistalRefinementPreview {
    receipt: RefinementReceipt,
    private: PrivateClip,
    primitive: usize,
    binding: usize,
    donor_slot: usize,
    selected: Vec<SelectedAppend>,
    transfers: Vec<SelectedTransfer>,
}

fn error(message: &str) -> String {
    format!("Distal refinement: {message}")
}
fn snapshot(owner: &NativeRetarget) -> Result<Vec<u8>, String> {
    if !matches!(&owner.model.source, SourceScene::Glb(_)) || owner.source_animation.is_some() {
        return Err(error("requires an ordinary contained skeletal GLB source"));
    }
    crate::import_scene::read(owner.model.preview_path(), LIMIT as u64)
}
fn scope(owner: &NativeRetarget, bytes: &[u8]) -> Result<RefinementScope, String> {
    let mut targets = BTreeSet::new();
    if owner.mapping.report.pairs.iter().any(|pair| {
        pair.target as usize >= owner.trusted.bones.len()
            || pair.source as usize >= owner.source_bones.len()
            || !targets.insert(pair.target)
    }) {
        return Err(error("invalid accepted source correspondence"));
    }
    Ok(RefinementScope {
        source_sha256: crate::display_adjustment::sha(bytes),
        target_fingerprint: owner.trusted.rig.fingerprint.clone(),
        mapping_sha256: crate::display_adjustment::sha(&owner.mapping_profile()?),
    })
}
/// Read actual geometry/chain evidence against the current owner. This may
/// report no distal proposal; it never confirms a weight-only region.
pub fn review(owner: &NativeRetarget, request: &Request) -> Result<DistalReview, String> {
    let source = snapshot(owner)?;
    Ok(DistalReview {
        scope: scope(owner, &source)?,
        request: request.clone(),
        report: chain_coverage_native::analyze(owner, request)?,
    })
}

fn selected_positions(
    primitive: &Primitive,
    source_faces: impl IntoIterator<Item = u32>,
) -> Result<BTreeSet<u32>, String> {
    let mut ids = BTreeSet::new();
    for f in source_faces {
        let corners = primitive
            .triangles
            .get(f as usize)
            .ok_or_else(|| error("confirmed face no longer exists"))?;
        for &c in corners {
            let v = *primitive
                .corner_to_position
                .get(c as usize)
                .ok_or_else(|| error("invalid confirmed corner"))?;
            if v as usize >= primitive.positions.len() {
                return Err(error("invalid confirmed position row"));
            }
            ids.insert(v);
            if ids.len() > MAX_SELECTED_ROWS {
                return Err(error("confirmed position budget exceeded"));
            }
        }
    }
    if ids.is_empty() {
        return Err(error("empty selected source region"));
    }
    Ok(ids)
}
fn chosen_append<'a>(
    report: &'a Report,
    selected: &[SelectedAppend],
) -> Result<Vec<(&'a str, [f64; 3])>, String> {
    if selected.is_empty()
        || selected.len() > MAX_APPEND
        || !report.confirmed_connected_region
        || report.tail.status != TailStatus::Proposed
    {
        return Err(error(
            "explicit connected face review with qualified distal proposals required",
        ));
    }
    let leaf = report
        .path
        .last()
        .ok_or_else(|| error("review path has no leaf"))?;
    let mut append = BTreeMap::new();
    for placement in &report.placements {
        if let StablePlacement::Append {
            original_leaf,
            ordinal,
            position,
        } = placement
        {
            if original_leaf != leaf
                || append
                    .insert(*ordinal, (original_leaf.as_str(), *position))
                    .is_some()
            {
                return Err(error("ambiguous append proposal identity"));
            }
        }
    }
    selected
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if s.ordinal != i + 1 {
                return Err(error(
                    "select only consecutive reviewed Append ordinals starting at one",
                ));
            }
            if s.name.contains('|') {
                return Err(error(
                    "new stable joint name contains an unsupported delimiter",
                ));
            }
            append
                .get(&s.ordinal)
                .copied()
                .ok_or_else(|| error("selected Append ordinal not present in the exact report"))
        })
        .collect()
}
/// Source geometry bind position -> original leaf local translation. New
/// descendants have identity rotation/scale, so each local offset is the
/// difference from the preceding cumulative donor-local translation.
fn local_offsets(
    ibm: m2m_scene::Affine64,
    positions: &[(&str, [f64; 3])],
) -> Result<(Vec<[f32; 3]>, f64), String> {
    let geometry_from_leaf = ibm
        .inverse()
        .ok_or_else(|| error("singular original leaf inverse bind"))?;
    let mut cumulative = [0f64; 3];
    let mut previous = [0f64; 3];
    let mut residual = 0f64;
    let mut offsets = Vec::with_capacity(positions.len());
    for (_, position) in positions {
        let local = ibm.transform_point(*position);
        let offset: [f32; 3] = std::array::from_fn(|i| (local[i] - previous[i]) as f32);
        if offset == [0.; 3] || offset.iter().any(|v| !v.is_finite()) {
            return Err(error(
                "distal proposal has no finite nonzero representable local offset",
            ));
        }
        for i in 0..3 {
            cumulative[i] += f64::from(offset[i]);
        }
        let actual = geometry_from_leaf.transform_point(cumulative);
        for (&a, &b) in actual.iter().zip(position) {
            let d = (a - b).abs();
            if !d.is_finite() || d > POS_TOL * b.abs().max(1.) {
                return Err(error(
                    "f32 local offset fails bind-space proposal readback tolerance",
                ));
            }
            residual = residual.max(d);
        }
        offsets.push(offset);
        previous = local;
    }
    Ok((offsets, residual))
}

/// Stage an independent privately owned GLB after rerunning the actual coverage
/// analysis and checking exact source, skeleton and current accepted mapping.
/// No native owner state or original asset is changed.
pub fn prepare_preview(
    owner: &NativeRetarget,
    reviewed: &DistalReview,
    selected: &[SelectedAppend],
    transfers: &[SelectedTransfer],
) -> Result<DistalRefinementPreview, String> {
    let original = snapshot(owner)?;
    let current = scope(owner, &original)?;
    if current != reviewed.scope {
        return Err(error("stale source, rig or mapping review"));
    }
    let report = chain_coverage_native::analyze(owner, &reviewed.request)?;
    if report != reviewed.report || report.rig_fingerprint != current.target_fingerprint {
        return Err(error(
            "coverage evidence changed; review actual source again",
        ));
    }
    let chosen = chosen_append(&report, selected)?;
    let Region::ConfirmedFaces(faces) = &reviewed.request.region else {
        return Err(error("weight-only support cannot authorize refinement"));
    };
    let primitive = faces
        .first()
        .ok_or_else(|| error("empty confirmed face region"))?
        .primitive;
    if faces.iter().any(|f| f.primitive != primitive) {
        return Err(error("one exact connected primitive region required"));
    }
    let SourceScene::Glb(validated) = &owner.model.source else {
        return Err(error("ordinary GLB required"));
    };
    let scene = validated.scene();
    let node = scene
        .nodes
        .get(report.mesh_node as usize)
        .ok_or_else(|| error("review mesh node missing"))?;
    let instance = node
        .instance
        .as_ref()
        .ok_or_else(|| error("review mesh instance missing"))?;
    let binding = instance
        .binding
        .ok_or_else(|| error("review source skin missing"))?
        .index();
    let bind = scene
        .bindings
        .get(binding)
        .ok_or_else(|| error("review binding missing"))?;
    let mesh = scene
        .meshes
        .get(report.mesh as usize)
        .ok_or_else(|| error("review mesh missing"))?;
    if instance.mesh.index() != report.mesh as usize || bind.skin.index() != report.skin as usize {
        return Err(error("review binding identity changed"));
    }
    let mesh_primitive = mesh
        .primitives
        .iter()
        .position(|p| p.index() == primitive as usize)
        .ok_or_else(|| error("confirmed primitive is outside selected source mesh"))?;
    let p = scene
        .primitives
        .get(primitive as usize)
        .ok_or_else(|| error("review primitive missing"))?;
    let positions = selected_positions(p, faces.iter().map(|f| f.triangle))?;
    if transfers.len() > positions.len() || transfers.len() > MAX_SELECTED_ROWS {
        return Err(error("transfer row budget exceeded"));
    }
    let mut unique = BTreeSet::new();
    for tr in transfers {
        if tr.primitive != primitive
            || !positions.contains(&tr.vertex)
            || !unique.insert(tr.vertex)
            || tr.ordinal == 0
            || tr.ordinal > selected.len()
        {
            return Err(error(
                "transfer must name one unique confirmed source row and selected Append ordinal",
            ));
        }
    }
    let leaf_id = chosen[0].0;
    let leaf = owner
        .trusted
        .bones
        .iter()
        .find(|b| b.id == leaf_id)
        .ok_or_else(|| error("stable leaf ID not in original owner"))?;
    let leaf_node = *owner
        .target
        .joint_nodes
        .get(usize::from(leaf.index))
        .ok_or_else(|| error("stable leaf source node missing"))?;
    let skin = scene
        .skins
        .get(report.skin as usize)
        .ok_or_else(|| error("review skin missing"))?;
    let donor_slot = skin
        .joints
        .iter()
        .position(|n| n.index() == leaf_node)
        .ok_or_else(|| error("stable leaf not in selected skin"))?;
    let ibm = *skin
        .inverse_bind_palette
        .as_ref()
        .and_then(|p| p.get(donor_slot))
        .ok_or_else(|| error("actual leaf inverse bind unavailable"))?;
    let (offsets, residual) = local_offsets(ibm, &chosen)?;
    let request = DistalAppendRequest {
        mesh_node: report.mesh_node as usize,
        leaf_node,
        joints: selected
            .iter()
            .zip(offsets)
            .map(|(s, offset)| DistalJoint {
                name: s.name.clone(),
                offset,
            })
            .collect(),
        regions: vec![ConfirmedRegion {
            primitive: mesh_primitive,
            vertices: positions.into_iter().collect(),
            transfers: transfers
                .iter()
                .map(|t| VertexTransfer {
                    vertex: t.vertex,
                    new_joint: t.ordinal - 1,
                })
                .collect(),
        }],
    };
    let mut limits = desktop_glb_limits();
    // Candidate must reopen via the normal contained desktop import limit.
    limits.codec.input_bytes = limits.codec.input_bytes.min(LIMIT);
    let result = m2m_glb_scene::preview_distal_append(&original, &request, &limits)
        .map_err(|e| error(&e.to_string()))?;
    if result.donor_slot != donor_slot
        || result.reassigned_rows != transfers.len()
        || result.appended_nodes.len() != selected.len()
        || result.appended_slots.len() != selected.len()
    {
        return Err(error(
            "private append receipt differs from selected proposal",
        ));
    }
    let preview_sha256 = crate::display_adjustment::sha(&result.bytes);
    let private = PrivateClip::new(&result.bytes)?;
    drop(result.bytes);
    drop(original);
    // No original source write; final snapshot readback rejects any external
    // change while the private proposal was being constructed.
    if scope(owner, &snapshot(owner)?)? != current {
        return Err(error("owner changed during private staging"));
    }
    Ok(DistalRefinementPreview {
        receipt: RefinementReceipt {
            scope: current,
            preview_sha256,
            appended_nodes: result.appended_nodes,
            appended_slots: result.appended_slots,
            reassigned_rows: result.reassigned_rows,
            max_bind_position_residual: residual,
            max_donor_local_matrix_residual: result.max_local_matrix_residual,
            previous_mapping_kind: owner.mapping.kind,
            motion_policy_requires_review: true,
        },
        private,
        primitive: primitive as usize,
        binding,
        donor_slot,
        selected: selected.to_vec(),
        transfers: transfers.to_vec(),
    })
}
fn verify_original_takes(
    original: &NativeRetarget,
    candidate: &NativeRetarget,
) -> Result<(), String> {
    if original.original_skeletal_takes.len() != candidate.original_skeletal_takes.len() {
        return Err(error("original take count changed"));
    }
    let mut budget = 0usize;
    for (a, b) in original
        .original_skeletal_takes
        .iter()
        .zip(&candidate.original_skeletal_takes)
    {
        if a.name != b.name
            || a.duration.to_bits() != b.duration.to_bits()
            || a.track_count != b.track_count
            || a.refusal() != b.refusal()
        {
            return Err(error("original take metadata or availability changed"));
        }
        if a.refusal().is_some() {
            continue;
        }
        let samples = (a.track_count as usize)
            .checked_mul(3)
            .ok_or_else(|| error("original take sample count overflow"))?;
        budget = budget
            .checked_add(samples)
            .filter(|n| *n <= MAX_TAKE_SAMPLE_CHANNELS)
            .ok_or_else(|| error("original take verification budget exceeded"))?;
        for t in [0., a.duration * 0.5, a.duration] {
            if a.sample(t)? != b.sample(t)? {
                return Err(error("original authored channel sample changed"));
            }
        }
    }
    Ok(())
}
impl DistalRefinementPreview {
    pub fn receipt(&self) -> &RefinementReceipt {
        &self.receipt
    }
    pub fn path(&self) -> &std::path::Path {
        self.private.path()
    }
    /// Reopen the private artifact as a complete independent native owner.
    /// Old explicit mappings are transferred only after stable graph and
    /// source skeleton verification. Original owner is never consumed or
    /// mutated; Drop remains Cancel. New joints remain unmapped.
    pub fn open_native(
        &self,
        assets: &Assets,
        original: &NativeRetarget,
        representative: &Clip,
    ) -> Result<NativeRetarget, String> {
        if scope(original, &snapshot(original)?)? != self.receipt.scope {
            return Err(error("stale owner while reopening private preview"));
        }
        if crate::display_adjustment::sha(&crate::import_scene::read(self.path(), LIMIT as u64)?)
            != self.receipt.preview_sha256
        {
            return Err(error("private preview digest changed"));
        }
        let mut candidate = NativeRetarget::open_selected_family(
            assets,
            &[self.path().to_owned()],
            representative,
            original.source_family,
        )?;
        if crate::display_adjustment::sha(&snapshot(&candidate)?) != self.receipt.preview_sha256 {
            return Err(error("reopened native snapshot mismatch"));
        }
        let old = original.trusted.bones.len();
        let n = self.selected.len();
        if candidate.trusted.rig.fingerprint == original.trusted.rig.fingerprint
            || candidate.trusted.bones.len() != old + n
            || candidate.trusted.bones.get(..old) != Some(original.trusted.bones.as_slice())
            || candidate.target.joint_nodes.get(..old)
                != Some(original.target.joint_nodes.as_slice())
            || candidate.target.joint_nodes.get(old..)
                != Some(self.receipt.appended_nodes.as_slice())
            || candidate.target.inverse_bind.get(..old)
                != Some(original.target.inverse_bind.as_slice())
            || candidate.trusted.snapshot_local.get(..old)
                != Some(original.trusted.snapshot_local.as_slice())
            || candidate
                .trusted
                .bind_rest
                .as_ref()
                .and_then(|r| r.get(..old))
                != original.trusted.bind_rest.as_deref()
            || candidate.source_bones != original.source_bones
            || candidate.source_family != original.source_family
            || original.model.stats.bones + n != candidate.model.stats.bones
            || original.model.stats.nodes + n != candidate.model.stats.nodes
            || original.model.stats.meshes != candidate.model.stats.meshes
            || original.model.stats.triangles != candidate.model.stats.triangles
            || original.model.stats.skins != candidate.model.stats.skins
            || original.model.stats.animations != candidate.model.stats.animations
            || original.model.stats.bounds != candidate.model.stats.bounds
            || original.target.indices != candidate.target.indices
            || original.target.vertices.len() != candidate.target.vertices.len()
        {
            return Err(error(
                "private native original skeleton or geometry preservation failed",
            ));
        }
        let old_profile: serde_json::Value = serde_json::from_slice(&original.mapping_profile()?)
            .map_err(|e| error(&e.to_string()))?;
        let new_profile: serde_json::Value = serde_json::from_slice(&candidate.mapping_profile()?)
            .map_err(|e| error(&e.to_string()))?;
        if old_profile["source_fingerprint"] != new_profile["source_fingerprint"] {
            return Err(error(
                "actual source skeleton fingerprint changed during reopen",
            ));
        }
        for (i, s) in self.selected.iter().enumerate() {
            let b = &candidate.trusted.bones[old + i];
            if b.display_name != s.name || usize::from(b.index) != self.receipt.appended_slots[i] {
                return Err(error("appended stable name/index readback mismatch"));
            }
        }
        // Confirm exact canonical skin slots and influence rows, independently
        // of renderer expansion/order. Only selected donor rows may change.
        let (SourceScene::Glb(a), SourceScene::Glb(b)) =
            (&original.model.source, &candidate.model.source)
        else {
            return Err(error("reopened source type changed"));
        };
        let (a, b) = (a.scene(), b.scene());
        if a.skins.len() != 1
            || b.skins.len() != 1
            || b.skins[0].joints.len() != old + n
            || b.skins[0].joints.get(..old) != Some(a.skins[0].joints.as_slice())
            || b.skins[0].joints[old..].iter().map(|x| x.index()).ne(self
                .receipt
                .appended_nodes
                .iter()
                .copied())
        {
            return Err(error("canonical skin slot order changed"));
        }
        let (a, b) = (
            a.bindings
                .get(self.binding)
                .ok_or_else(|| error("original binding missing"))?,
            b.bindings
                .get(self.binding)
                .ok_or_else(|| error("candidate binding missing"))?,
        );
        if a.influences.len() != b.influences.len() {
            return Err(error("influence primitive count changed"));
        }
        let transfers = self
            .transfers
            .iter()
            .map(|t| (t.vertex as usize, t.ordinal))
            .collect::<BTreeMap<_, _>>();
        let mut changed = 0usize;
        for (a, b) in a.influences.iter().zip(&b.influences) {
            if a.primitive != b.primitive || a.rows.len() != b.rows.len() {
                return Err(error("influence primitive identity or row count changed"));
            }
            for (i, (a_row, b_row)) in a.rows.iter().zip(&b.rows).enumerate() {
                if a_row.len() != b_row.len() {
                    return Err(error("source influence lane count changed"));
                }
                let expected = (a.primitive.index() == self.primitive)
                    .then(|| transfers.get(&i))
                    .flatten()
                    .copied();
                for (a, b) in a_row.iter().zip(b_row) {
                    let slot = if a.joint_slot as usize == self.donor_slot && a.weight > 0. {
                        if let Some(ordinal) = expected {
                            changed += 1;
                            self.receipt.appended_slots[ordinal - 1] as u32
                        } else {
                            a.joint_slot
                        }
                    } else {
                        a.joint_slot
                    };
                    if b.joint_slot != slot || a.weight.to_bits() != b.weight.to_bits() {
                        return Err(error(
                            "unselected influence or original weight value changed",
                        ));
                    }
                }
            }
        }
        if changed != self.receipt.reassigned_rows {
            return Err(error("selected transfer row readback count differs"));
        }
        for (a, b) in original
            .target
            .vertices
            .iter()
            .zip(&candidate.target.vertices)
        {
            if a.position != b.position
                || a.normal != b.normal
                || a.tex_coord != b.tex_coord
                || a.pbr_uv != b.pbr_uv
                || a.tangent != b.tangent
                || a.color != b.color
                || a.weights.map(f32::to_bits) != b.weights.map(f32::to_bits)
            {
                return Err(error("native mesh attributes or original weights changed"));
            }
        }
        verify_original_takes(original, &candidate)?;
        // Restore only the exact old explicit correspondence on the proven
        // prefix. The new fingerprint cannot accept the old full map profile;
        // retaining an old automatic/direct route would overclaim parity.
        candidate.clear_pairs();
        for pair in &original.mapping.report.pairs {
            if pair.target as usize >= old {
                return Err(error("invalid original mapping target"));
            }
            candidate.set_pair(pair.target, pair.source)?;
        }
        let pairs = |o: &NativeRetarget| {
            o.mapping
                .report
                .pairs
                .iter()
                .map(|p| (p.target, p.source))
                .collect::<BTreeSet<_>>()
        };
        if pairs(original) != pairs(&candidate)
            || !candidate.motion_limits()?.is_empty()
            || candidate.mapping.kind != MappingType::Custom
        {
            return Err(error("private exact correspondence restoration failed"));
        }
        if scope(original, &snapshot(original)?)? != self.receipt.scope {
            return Err(error("original owner changed during private reopen"));
        }
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use m2m_scene::Affine64;
    #[test]
    fn exact_geometry_bind_to_leaf_local_translation_not_world_pose() {
        let leaf_from_geometry = Affine64([0., -2., 0., 4., 0., 0., 0., 0., 8., 4., 6., 8.]);
        let geometry_from_leaf = leaf_from_geometry.inverse().unwrap();
        let a = geometry_from_leaf.transform_point([0., 0.5, 0.]);
        let b = geometry_from_leaf.transform_point([0., 0.75, 0.125]);
        let (offsets, residual) =
            local_offsets(leaf_from_geometry, &[("leaf", a), ("leaf", b)]).unwrap();
        assert_eq!(offsets, [[0., 0.5, 0.], [0., 0.25, 0.125]]);
        assert!(residual < 1e-12);
        assert!(local_offsets(leaf_from_geometry, &[("leaf", a), ("leaf", a)]).is_err());
    }

}
