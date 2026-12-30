//! Private native Retarget mesh topology/skin-seam diagnostics. No GUI/MCP
//! command, source write, current owner mutation or automatic repair.
//! Scope: single contained GLB primitive, normalized linear skinning, exact
//! source-position/skin-slot authority. Owner explicitly selects source rows.
use crate::{
    catalog::{Assets, Clip},
    import_scene::{desktop_glb_limits, ImportedModel, SourceScene},
    remix_core::PrivateClip,
    retarget::NativeRetarget,
};
use m2m_glb::{parse_glb_strict, read_accessor, Accessor, StrictLimits};
use m2m_scene::{
    preview_linear_skin_seams, review_linear_skin_seams, review_mesh_topology, Influence,
    Primitive, PrimitiveInfluences, SeamChoice, SeamGroup, SkinBinding,
};
use serde_json::{json, Value};
mod reconciled;
pub use reconciled::{
    attempt_reconciled_preview, prepare_reconciled_preview, ReconciledAttempt,
    ReconciledSeamPreview,
};
const LIMIT: usize = 64 * 1024 * 1024;
const PAGE: usize = 16;
const TOLERANCE: f64 = 1e-6;
const WEIGHT_EPSILON: f64 = 1e-5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeamScope {
    pub source_sha256: String,
    pub node: usize,
    pub binding: usize,
    pub mesh: usize,
    pub primitive: usize,
    pub mesh_primitive: usize,
}
#[derive(Clone, Debug)]
pub struct TopologySummary {
    pub source_boundary_edges: usize,
    pub geometric_boundary_edges: usize,
    pub geometric_nonmanifold_edges: usize,
    pub geometric_inconsistent_winding_edges: usize,
    pub geometric_degenerate_faces: usize,
    pub geometric_opening_candidates: usize,
    pub geometric_ambiguous_boundaries: usize,
    pub ambiguous_distance_groups: usize,
    pub resolved_closed_edge_manifold: bool,
}
#[derive(Clone, Debug)]
pub struct SeamPage {
    pub scope: SeamScope,
    pub topology: TopologySummary,
    pub paired_boundary_edges: usize,
    pub mismatched_weight_edges: usize,
    pub ambiguous_edge_groups: usize,
    pub group_count: usize,
    pub groups: Vec<SeamGroup>,
    pub next_offset: Option<usize>,
    /// Weight mismatch is a deformation-risk diagnostic, not measured animation
    /// displacement. Preview selected source/target poses before accepting.
    pub preview_available: bool,
}

struct Selection<'a> {
    scope: SeamScope,
    p: &'a Primitive,
    weights: &'a PrimitiveInfluences,
    binding: &'a SkinBinding,
    single_mesh_instance: bool,
}
fn sha(bytes: &[u8]) -> String {
    crate::display_adjustment::sha(bytes)
}
fn snapshot(model: &ImportedModel) -> Result<Vec<u8>, String> {
    crate::import_scene::read(model.preview_path(), LIMIT as u64)
}
fn selected<'a>(
    model: &'a ImportedModel,
    source_sha256: &str,
    binding: usize,
    primitive: usize,
) -> Result<Selection<'a>, String> {
    let SourceScene::Glb(scene) = &model.source else {
        return Err("Seam review currently requires a contained canonical GLB model".into());
    };
    let scene = scene.scene();
    let b = scene
        .bindings
        .get(binding)
        .ok_or("Unknown source binding ID")?;
    if !b.deformation.is_linear_normalized() {
        return Err("Seam review requires normalized-linear skinning".into());
    }
    let mesh = b.mesh.index();
    let m = scene.meshes.get(mesh).ok_or("Source mesh missing")?;
    let mesh_primitive = m
        .primitives
        .iter()
        .position(|p| p.index() == primitive)
        .ok_or("Primitive is not part of selected source binding")?;
    let weights = b
        .influences
        .iter()
        .find(|r| r.primitive.index() == primitive)
        .ok_or("Selected primitive has no influence table")?;
    let p = scene
        .primitives
        .get(primitive)
        .ok_or("Source primitive missing")?;
    let mut owners = scene.nodes.iter().enumerate().filter(|(_, n)| {
        n.instance
            .as_ref()
            .and_then(|i| i.binding)
            .is_some_and(|id| id.index() == binding)
    });
    let (node, _) = owners.next().ok_or("Selected binding has no source node")?;
    if owners.next().is_some() {
        return Err("Ambiguous selected binding owner".into());
    }
    let single_mesh_instance = scene
        .nodes
        .iter()
        .filter(|n| n.instance.as_ref().is_some_and(|i| i.mesh.index() == mesh))
        .count()
        == 1;
    Ok(Selection {
        scope: SeamScope {
            source_sha256: source_sha256.to_owned(),
            node,
            binding,
            mesh,
            primitive,
            mesh_primitive,
        },
        p,
        weights,
        binding: b,
        single_mesh_instance,
    })
}
/// Exact stable IDs from accepted source, with no arbitrary owner filesystem path.
pub fn seam_scopes(model: &ImportedModel) -> Result<Vec<SeamScope>, String> {
    let digest = sha(&snapshot(model)?);
    let SourceScene::Glb(scene) = &model.source else {
        return Err("Seam review requires GLB".into());
    };
    let mut scopes = Vec::new();
    for (i, b) in scene.scene().bindings.iter().enumerate() {
        if !b.deformation.is_linear_normalized() {
            continue;
        }
        for r in &b.influences {
            if scopes.len() >= 1024 {
                return Err("Source seam scope inventory exceeds bound".into());
            }
            scopes.push(selected(model, &digest, i, r.primitive.index())?.scope);
        }
    }
    Ok(scopes)
}
fn checked<'a>(
    model: &'a ImportedModel,
    bytes: &[u8],
    scope: &SeamScope,
) -> Result<Selection<'a>, String> {
    let sel = selected(model, &sha(bytes), scope.binding, scope.primitive)?;
    if sel.scope != *scope {
        return Err("Stale or mismatching exact source seam scope".into());
    }
    Ok(sel)
}
pub fn review_page(
    model: &ImportedModel,
    scope: &SeamScope,
    offset: usize,
    limit: usize,
) -> Result<SeamPage, String> {
    if !(1..=PAGE).contains(&limit) {
        return Err("Seam page limit must be 1–16".into());
    }
    let bytes = snapshot(model)?;
    let s = checked(model, &bytes, scope)?;
    let t = review_mesh_topology(s.p, TOLERANCE).map_err(|e| format!("Topology review: {e:?}"))?;
    let r = review_linear_skin_seams(
        s.p,
        s.weights,
        &s.binding.deformation,
        TOLERANCE,
        WEIGHT_EPSILON,
    )
    .map_err(|e| format!("Weight seam review: {e:?}"))?;
    let g = &t.distance_grouped;
    let topology = TopologySummary {
        source_boundary_edges: t.raw.boundary_edges,
        geometric_boundary_edges: g.boundary_edges,
        geometric_nonmanifold_edges: g.nonmanifold_edges,
        geometric_inconsistent_winding_edges: g.inconsistent_winding_edges,
        geometric_degenerate_faces: g.degenerate_faces,
        geometric_opening_candidates: g
            .boundaries
            .iter()
            .filter(|b| b.kind == m2m_scene::BoundaryKind::ClosedOpeningCandidate)
            .count(),
        geometric_ambiguous_boundaries: g
            .boundaries
            .iter()
            .filter(|b| b.kind == m2m_scene::BoundaryKind::AmbiguousBoundary)
            .count(),
        ambiguous_distance_groups: t.ambiguous_distance_groups,
        resolved_closed_edge_manifold: t.resolved_closed_edge_manifold(),
    };
    if offset > r.groups.len() {
        return Err("Seam page offset exceeds exact group inventory".into());
    }
    let group_count = r.groups.len();
    let preview_available = s.single_mesh_instance
        && s.weights.rows.iter().all(|r| r.len() <= 4)
        && parse_glb_strict(&bytes, &StrictLimits::default()).is_ok_and(|g| {
            let attrs =
                &g.json()["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"];
            attrs.as_object().is_some_and(|a| {
                a.contains_key("JOINTS_0")
                    && a.contains_key("WEIGHTS_0")
                    && !a.keys().any(|k| {
                        (k.starts_with("JOINTS_") && k != "JOINTS_0")
                            || (k.starts_with("WEIGHTS_") && k != "WEIGHTS_0")
                    })
            })
        });
    let groups = r.groups.into_iter().skip(offset).take(limit).collect();
    Ok(SeamPage {
        scope: scope.clone(),
        topology,
        paired_boundary_edges: r.paired_edges,
        mismatched_weight_edges: r.mismatched_pairs,
        ambiguous_edge_groups: r.ambiguous_edge_groups,
        group_count,
        groups,
        next_offset: (offset + limit < group_count).then_some(offset + limit),
        preview_available,
    })
}
/// Return exact candidate row authority options, bounded to one group.
/// Source ordering, joint slots and nonzero weights remain intact.
pub fn authority_rows(
    model: &ImportedModel,
    scope: &SeamScope,
    members: &[u32],
) -> Result<Vec<(u32, Vec<Influence>)>, String> {
    if members.len() > 64 {
        return Err("Seam group exceeds bound".into());
    }
    let bytes = snapshot(model)?;
    let s = checked(model, &bytes, scope)?;
    let r = review_linear_skin_seams(
        s.p,
        s.weights,
        &s.binding.deformation,
        TOLERANCE,
        WEIGHT_EPSILON,
    )
    .map_err(|e| format!("Weight seam review: {e:?}"))?;
    if !r.groups.iter().any(|g| g.positions == members) {
        return Err("Stale or unknown exact seam group".into());
    }
    members
        .iter()
        .map(|&id| {
            let row = s
                .weights
                .rows
                .get(id as usize)
                .ok_or("Unknown source point")?;
            if row.len() > 64 {
                return Err("Authority row exceeds review budget".into());
            }
            Ok((id, row.clone()))
        })
        .collect()
}
fn idx(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or("Invalid source GLB index".into())
}
fn rows_equal(a: &[Influence], b: &[Influence]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.joint_slot == b.joint_slot && a.weight.to_bits() == b.weight.to_bits())
}
fn raw_weights(j: &Accessor, w: &Accessor, row: usize) -> Result<Vec<Influence>, String> {
    let slots = j.u16_4(row).map_err(|e| e.to_string())?;
    let at = row.checked_mul(4).ok_or("Influence row extent")?;
    let vals = match w {
        Accessor::Float(v) => v
            .get(at..at + 4)
            .ok_or("Weight row missing")?
            .iter()
            .map(|&n| f64::from(n))
            .collect::<Vec<_>>(),
        Accessor::U8(v) => v
            .get(at..at + 4)
            .ok_or("Weight row missing")?
            .iter()
            .map(|&n| f64::from(n) / 255.)
            .collect(),
        Accessor::U16(v) => v
            .get(at..at + 4)
            .ok_or("Weight row missing")?
            .iter()
            .map(|&n| f64::from(n) / 65535.)
            .collect(),
        _ => return Err("Unsupported raw weight storage".into()),
    };
    Ok(slots
        .into_iter()
        .zip(vals)
        .filter(|(_, w)| *w != 0.)
        .map(|(slot, weight)| Influence {
            joint_slot: u32::from(slot),
            weight,
        })
        .collect())
}
fn copy_rows<T: Copy>(raw: &[T], authority: &BTreeAuthority) -> Result<Vec<T>, String> {
    let mut out = raw.to_vec();
    for (&dst, &src) in authority {
        let a = src.checked_mul(4).ok_or("Source authority row extent")?;
        let b = dst
            .checked_mul(4)
            .ok_or("Destination authority row extent")?;
        let from = raw.get(a..a + 4).ok_or("Source authority missing")?;
        out.get_mut(b..b + 4)
            .ok_or("Destination authority missing")?
            .copy_from_slice(from);
    }
    Ok(out)
}
type BTreeAuthority = std::collections::BTreeMap<usize, usize>;
fn append_rows(
    doc: &mut Value,
    bin: &mut Vec<u8>,
    old: usize,
    raw: Accessor,
    authority: &BTreeAuthority,
    n: usize,
) -> Result<usize, String> {
    let mut meta = doc["accessors"]
        .as_array()
        .and_then(|a| a.get(old))
        .cloned()
        .ok_or("Source accessor missing")?;
    if meta["type"] != "VEC4"
        || idx(&meta["count"])? != n
        || raw.len() != n.checked_mul(4).ok_or("Weight extent")?
    {
        return Err("Source influence row extent differs".into());
    }
    let (payload, flat): (Vec<u8>, Vec<f64>) = match raw {
        Accessor::U8(v) => {
            let v = copy_rows(&v, authority)?;
            let flat = v.iter().map(|&x| f64::from(x)).collect();
            (v, flat)
        }
        Accessor::U16(v) => {
            let v = copy_rows(&v, authority)?;
            (
                v.iter().flat_map(|x| x.to_le_bytes()).collect(),
                v.iter().map(|&x| f64::from(x)).collect(),
            )
        }
        Accessor::Float(v) => {
            let v = copy_rows(&v, authority)?;
            (
                v.iter().flat_map(|x| x.to_le_bytes()).collect(),
                v.iter().map(|&x| f64::from(x)).collect(),
            )
        }
        _ => return Err("Unsupported influence component storage".into()),
    };
    let padding = (4 - bin.len() % 4) % 4;
    if bin
        .len()
        .checked_add(padding)
        .and_then(|n| n.checked_add(payload.len()))
        .is_none_or(|n| n > LIMIT)
    {
        return Err("Preview influence buffers exceed bound".into());
    }
    bin.resize(bin.len() + padding, 0);
    let offset = bin.len();
    bin.extend_from_slice(&payload);
    let views = doc["bufferViews"]
        .as_array_mut()
        .ok_or("Source bufferViews missing")?;
    let view = views.len();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":payload.len(),"target":34962}));
    let object = meta.as_object_mut().ok_or("Source accessor not object")?;
    object.remove("sparse");
    object.remove("byteOffset");
    object.insert("bufferView".into(), json!(view));
    for (name, is_min) in [("min", true), ("max", false)] {
        if object.contains_key(name) {
            let mut extent = if is_min {
                [f64::INFINITY; 4]
            } else {
                [f64::NEG_INFINITY; 4]
            };
            for row in flat.as_chunks::<4>().0 {
                for (i, &v) in row.iter().enumerate() {
                    extent[i] = if is_min {
                        extent[i].min(v)
                    } else {
                        extent[i].max(v)
                    };
                }
            }
            object.insert(name.into(), json!(extent));
        }
    }
    let accessors = doc["accessors"]
        .as_array_mut()
        .ok_or("Source accessors missing")?;
    let id = accessors.len();
    accessors.push(meta);
    Ok(id)
}
/// Private preview artifact. No commit method: callers reopen it as an
/// independent candidate owner, validate animation/render metrics, and retain
/// their original owner for Cancel.
pub struct SeamPreview {
    pub source_scope: SeamScope,
    pub preview_sha256: String,
    private: PrivateClip,
}
impl SeamPreview {
    pub fn path(&self) -> &std::path::Path {
        self.private.path()
    }
    /// Native preview/bake from the exact same privately rewritten GLB.
    /// Restore mapping only after exact skeleton fingerprint agreement.
    pub fn open_native(
        &self,
        assets: &Assets,
        original: &NativeRetarget,
        representative: &Clip,
    ) -> Result<NativeRetarget, String> {
        let bytes = snapshot(&original.model)?;
        checked(&original.model, &bytes, &self.source_scope)?;
        if sha(&crate::import_scene::read(self.path(), LIMIT as u64)?) != self.preview_sha256 {
            return Err("Private seam preview bytes changed".into());
        }
        drop(bytes);
        let mut candidate = NativeRetarget::open_selected_family(
            assets,
            &[self.path().to_owned()],
            representative,
            original.source_family,
        )?;
        if candidate.trusted.rig.fingerprint != original.trusted.rig.fingerprint {
            return Err("Seam preview changed target rig fingerprint".into());
        }
        candidate.apply_mapping_profile(&original.mapping_profile()?)?;
        if let Some((selections, scope, frame)) = original.adaptive_chains()? {
            candidate.set_adaptive_chains(selections.to_vec(), scope, Some(frame))?;
        }
        candidate.set_motion_limits(original.motion_limits()?.to_vec())?;
        Ok(candidate)
    }
}
/// Build new raw influence streams preserving original component representation,
/// including zero-weight joint slots, sparse effective rows and all unselected
/// rows. Never rewrite a shared accessor or original buffer.
pub fn prepare_preview(
    model: &ImportedModel,
    scope: &SeamScope,
    choices: &[SeamChoice],
) -> Result<SeamPreview, String> {
    if choices.is_empty() || choices.len() > 1024 {
        return Err("Explicit seam choices required (max1024)".into());
    }
    let bytes = snapshot(model)?;
    let s = checked(model, &bytes, scope)?;
    if !s.single_mesh_instance {
        return Err("Shared mesh ownership requires explicit per-instance duplication; no silent cross-instance edit".into());
    }
    let review = preview_linear_skin_seams(
        s.p,
        s.weights,
        &s.binding.deformation,
        TOLERANCE,
        WEIGHT_EPSILON,
        choices,
        4,
    )
    .map_err(|e| format!("Seam preview: {e:?}"))?;
    let authority = choices
        .iter()
        .flat_map(|c| {
            c.positions
                .iter()
                .map(move |&dst| (dst as usize, c.copy_from as usize))
        })
        .collect::<BTreeAuthority>();
    let original = parse_glb_strict(&bytes, &StrictLimits::default()).map_err(|e| e.to_string())?;
    let source =
        &original.json()["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"];
    let attrs = source
        .as_object()
        .ok_or("Missing source primitive attributes")?;
    if attrs.keys().any(|k| {
        (k.starts_with("JOINTS_") && k != "JOINTS_0")
            || (k.starts_with("WEIGHTS_") && k != "WEIGHTS_0")
    }) {
        return Err("Preview supports one exact four-lane influence set; no truncation".into());
    }
    let joint_id = idx(&source["JOINTS_0"])?;
    let weight_id = idx(&source["WEIGHTS_0"])?;
    let ja = &original.json()["accessors"][joint_id];
    let wa = &original.json()["accessors"][weight_id];
    let norm = |a: &Value| {
        a.get("normalized")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    if !matches!(ja["componentType"].as_u64(), Some(5121 | 5123))
        || norm(ja)
        || !matches!(
            (wa["componentType"].as_u64(), norm(wa)),
            (Some(5126), false) | (Some(5121 | 5123), true)
        )
    {
        return Err("Unsupported source four-lane influence representation".into());
    }
    let joints = read_accessor(&original, joint_id).map_err(|e| e.to_string())?;
    let weights = read_accessor(&original, weight_id).map_err(|e| e.to_string())?;
    let n = s.p.positions.len();
    for (i, row) in s.weights.rows.iter().enumerate() {
        if !rows_equal(row, &raw_weights(&joints, &weights, i)?) {
            return Err("Raw source/canonical skin influence mismatch".into());
        }
    }
    drop(original);
    let (mut doc, mut bin) =
        m2m_glb::materialize_contained_glb(&bytes, LIMIT).map_err(|e| e.to_string())?;
    drop(bytes);
    let before = doc.clone();
    let original_bin_len = bin.len();
    let original_bin_sha = sha(&bin);
    let new_joints = append_rows(&mut doc, &mut bin, joint_id, joints, &authority, n)?;
    let new_weights = append_rows(&mut doc, &mut bin, weight_id, weights, &authority, n)?;
    let a = &mut doc["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"];
    a["JOINTS_0"] = json!(new_joints);
    a["WEIGHTS_0"] = json!(new_weights);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let preview_bytes = crate::full_glb_export::encode(&doc, &bin)?;
    // Verify unchanged raw metadata/binary prefix; appended accessors alone
    // own changed influence rows. Materialization of compressed source is
    // confined to this private candidate, with existing views preserved.
    let mut restored = doc;
    restored["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"]["JOINTS_0"] =
        json!(joint_id);
    restored["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"]["WEIGHTS_0"] =
        json!(weight_id);
    restored["accessors"]
        .as_array_mut()
        .ok_or("Preview accessories missing")?
        .truncate(
            before["accessors"]
                .as_array()
                .ok_or("Source accessors missing")?
                .len(),
        );
    restored["bufferViews"]
        .as_array_mut()
        .ok_or("Preview views missing")?
        .truncate(
            before["bufferViews"]
                .as_array()
                .ok_or("Source views missing")?
                .len(),
        );
    restored["buffers"][0]["byteLength"] = before["buffers"][0]["byteLength"].clone();
    if restored != before
        || crate::full_glb_export::binary(&preview_bytes)?
            .get(..original_bin_len)
            .is_none_or(|prefix| sha(prefix) != original_bin_sha)
    {
        return Err("Preview changed non-influence source content".into());
    }
    let scene = m2m_glb_scene::decode(&preview_bytes, &desktop_glb_limits())
        .map_err(|e| format!("Private seam preview decode: {e}"))?;
    let p = &scene.scene().primitives[scope.primitive];
    let b = &scene.scene().bindings[scope.binding];
    let rows = b
        .influences
        .iter()
        .find(|r| r.primitive.index() == scope.primitive)
        .ok_or("Preview influence scope missing")?;
    if p.positions != s.p.positions
        || p.corner_to_position != s.p.corner_to_position
        || p.triangles != s.p.triangles
        || rows.rows.len() != review.rows.len()
        || rows
            .rows
            .iter()
            .zip(&review.rows)
            .any(|(a, b)| !rows_equal(a, b))
    {
        return Err("Preview geometry or exact selected influence verification failed".into());
    }
    Ok(SeamPreview {
        source_scope: scope.clone(),
        preview_sha256: sha(&preview_bytes),
        private: PrivateClip::new(&preview_bytes)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_raw_row_copy_and_extent_refusal() {
        let v = [1u16, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let choices = BTreeAuthority::from([(1, 0), (2, 1)]);
        // Source rows, not sequentially modified rows, are authoritative.
        assert_eq!(
            copy_rows(&v, &choices).unwrap(),
            [1, 2, 3, 4, 1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(v, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert!(copy_rows(&v, &BTreeAuthority::from([(3, 0)])).is_err());
        assert!(copy_rows(&v, &BTreeAuthority::from([(0, 3)])).is_err());
    }
}
