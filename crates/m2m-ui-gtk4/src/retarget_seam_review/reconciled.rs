//! Explicit private, bounded arbitrary weight-row reconciliation. Original
//! accessor component representation and every anchor row are preserved.
use super::*;
use crate::retarget::RetargetBake;
use m2m_skin_core::{
    seam_reconcile::{
        propose_seam_reconciliation, ReconcileInput, ReconcileProposal, ReconcileStatus,
    },
    SkinVertex,
};
use std::collections::BTreeSet;

/// Private capability issued only after the actual solver and serialized-row
/// verification. The preview is provisional; run native comparative metrics
/// over all authored takes and selected retarget bakes before owner review.
pub struct ReconciledSeamPreview {
    preview: SeamPreview,
    editable: Vec<u32>,
    expected: PrimitiveInfluences,
    proposal: ReconcileProposal,
}
impl ReconciledSeamPreview {
    pub fn preview(&self) -> &SeamPreview {
        &self.preview
    }
    pub fn proposal(&self) -> &ReconcileProposal {
        &self.proposal
    }
    pub(crate) fn editable(&self) -> &[u32] {
        &self.editable
    }
    pub(crate) fn expected(&self) -> &PrimitiveInfluences {
        &self.expected
    }
}
fn validate_row(row: &SkinVertex, slot_count: usize) -> Result<(), String> {
    let mut support = BTreeSet::new();
    if row.joints.iter().any(|&j| j as usize >= slot_count)
        || row
            .weights
            .iter()
            .any(|w| !w.is_finite() || !(0. ..=1.).contains(w))
        || (row.weights.iter().sum::<f64>() - 1.).abs() > 1e-10
        || row
            .joints
            .iter()
            .zip(row.weights)
            .any(|(&j, w)| w > 0. && !support.insert(j))
    {
        return Err("Invalid reconciled four-lane simplex row".into());
    }
    Ok(())
}
fn integer_simplex(weights: [f64; 4], max: u32) -> Result<[u32; 4], String> {
    let scaled = weights.map(|w| w * f64::from(max));
    let mut out = scaled.map(|w| w.floor() as u32);
    let missing = max
        .checked_sub(out.iter().sum::<u32>())
        .ok_or("Quantized simplex overflow")?;
    if missing > 4 {
        return Err("Quantized simplex residue exceeds four lanes".into());
    }
    let mut order = [0, 1, 2, 3];
    order.sort_by(|&a, &b| {
        (scaled[b] - f64::from(out[b]))
            .total_cmp(&(scaled[a] - f64::from(out[a])))
            .then(a.cmp(&b))
    });
    for &i in order.iter().take(missing as usize) {
        out[i] += 1;
    }
    if out.iter().zip(weights).any(|(&v, w)| {
        (w == 0. && v != 0)
            || v > max
            || (f64::from(v) / f64::from(max) - w).abs() > 1. / f64::from(max) + 1e-10
    }) {
        return Err("Quantized simplex invalid or exceeds one stored unit".into());
    }
    Ok(out)
}
fn encode_row(
    joints: &mut Accessor,
    weights: &mut Accessor,
    id: usize,
    row: &SkinVertex,
    slot_count: usize,
) -> Result<(), String> {
    validate_row(row, slot_count)?;
    let start = id.checked_mul(4).ok_or("Influence extent")?;
    let end = start.checked_add(4).ok_or("Influence extent")?;
    match joints {
        Accessor::U8(v) => {
            let a = row.joints.map(u8::try_from);
            let a = a
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Reconciled joint exceeds authored U8 storage")?;
            v.get_mut(start..end)
                .ok_or("Joint row missing")?
                .copy_from_slice(&a);
        }
        Accessor::U16(v) => {
            let a = row.joints.map(u16::try_from);
            let a = a
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Reconciled joint exceeds authored U16 storage")?;
            v.get_mut(start..end)
                .ok_or("Joint row missing")?
                .copy_from_slice(&a);
        }
        _ => return Err("Unsupported reconciled joint storage".into()),
    }
    match weights {
        Accessor::Float(v) => {
            let a = row.weights.map(|w| w as f32);
            if (a.iter().map(|&w| f64::from(w)).sum::<f64>() - 1.).abs() > 1e-6 {
                return Err("Serialized FLOAT simplex outside tolerance".into());
            }
            v.get_mut(start..end)
                .ok_or("Weight row missing")?
                .copy_from_slice(&a);
        }
        Accessor::U8(v) => {
            let a = integer_simplex(row.weights, 255)?.map(|w| w as u8);
            v.get_mut(start..end)
                .ok_or("Weight row missing")?
                .copy_from_slice(&a);
        }
        Accessor::U16(v) => {
            let a = integer_simplex(row.weights, 65535)?.map(|w| w as u16);
            v.get_mut(start..end)
                .ok_or("Weight row missing")?
                .copy_from_slice(&a);
        }
        _ => return Err("Unsupported reconciled weight storage".into()),
    }
    Ok(())
}
/// Uses actual native authored/retarget palettes generated from owner, not a
/// client-supplied claim of eligibility. The returned artifact is never a commit.
pub enum ReconciledAttempt {
    Refused(Box<ReconcileProposal>),
    Candidate(Box<ReconciledSeamPreview>),
}
pub fn prepare_reconciled_preview(
    owner: &NativeRetarget,
    scope: &SeamScope,
    groups: &[Vec<u32>],
    editable: &[u32],
    bakes: &[&RetargetBake],
    iterations: usize,
) -> Result<ReconciledSeamPreview, String> {
    match attempt_reconciled_preview(owner, scope, groups, editable, bakes, iterations)? {
        ReconciledAttempt::Refused(p) => Err(format!(
            "Reconciliation refused before serialization: {:?}",
            p.status
        )),
        ReconciledAttempt::Candidate(p) => Ok(*p),
    }
}
pub fn attempt_reconciled_preview(
    owner: &NativeRetarget,
    scope: &SeamScope,
    groups: &[Vec<u32>],
    editable: &[u32],
    bakes: &[&RetargetBake],
    iterations: usize,
) -> Result<ReconciledAttempt, String> {
    let model = &owner.model;
    let bytes = snapshot(model)?;
    let s = checked(model, &bytes, scope)?;
    if !s.single_mesh_instance {
        return Err("Reconciliation refuses shared mesh ownership".into());
    }
    if editable.is_empty() || editable.len() > 128 || groups.is_empty() || groups.len() > 64 {
        return Err("Explicit bounded reconciliation region required".into());
    }
    let edited = editable.iter().copied().collect::<BTreeSet<_>>();
    if edited.len() != editable.len() || edited.iter().any(|&i| i as usize >= s.p.positions.len()) {
        return Err("Invalid reconciliation region".into());
    }
    let review = review_linear_skin_seams(
        s.p,
        s.weights,
        &s.binding.deformation,
        TOLERANCE,
        WEIGHT_EPSILON,
    )
    .map_err(|e| format!("Seam review: {e:?}"))?;
    if groups
        .iter()
        .any(|g| !review.groups.iter().any(|r| r.positions == *g))
    {
        return Err("Stale or unknown exact seam group".into());
    }
    let SourceScene::Glb(scene) = &model.source else {
        return Err("Reconciliation requires GLB".into());
    };
    let scene = scene.scene();
    let skin = &scene.skins[s.binding.skin.index()];
    if skin
        .joints
        .iter()
        .map(|n| n.index())
        .ne(owner.target.joint_nodes.iter().copied())
    {
        return Err("Source joints differ from native palette".into());
    }
    if !s.p.morph_targets.is_empty() {
        return Err("Reconciliation of morphed source geometry not qualified".into());
    }
    let plan = m2m_scene::plan_seam_metrics(s.p, &s.p.positions, editable, TOLERANCE)
        .map_err(|e| format!("Seam plan: {e:?}"))?;
    let pairs = plan
        .local_paired_edges
        .iter()
        .flat_map(|e| e.first.into_iter().zip(e.second))
        .map(|(a, b)| [a as u32, b as u32])
        .collect::<Vec<_>>();
    let indices =
        s.p.triangles
            .iter()
            .flatten()
            .map(|&c| s.p.corner_to_position[c as usize])
            .collect::<Vec<_>>();
    let original = parse_glb_strict(&bytes, &StrictLimits::default()).map_err(|e| e.to_string())?;
    let attrs =
        &original.json()["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"];
    if attrs.as_object().is_none_or(|a| {
        a.keys().any(|k| {
            (k.starts_with("JOINTS_") && k != "JOINTS_0")
                || (k.starts_with("WEIGHTS_") && k != "WEIGHTS_0")
        })
    }) {
        return Err("Reconciliation requires exactly one four-lane skin set".into());
    }
    let joint_id = idx(&attrs["JOINTS_0"])?;
    let weight_id = idx(&attrs["WEIGHTS_0"])?;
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
        return Err("Unsupported reconciliation influence storage".into());
    }
    let mut joints = read_accessor(&original, joint_id).map_err(|e| e.to_string())?;
    let mut weights = read_accessor(&original, weight_id).map_err(|e| e.to_string())?;
    let n = s.p.positions.len();
    if joints.len() != n.checked_mul(4).ok_or("Influence extent")?
        || weights.len() != joints.len()
        || s.weights.rows.len() != n
    {
        return Err("Source influence row extent differs".into());
    }
    let mut source = Vec::with_capacity(n);
    for (i, row) in s.weights.rows.iter().enumerate() {
        if !rows_equal(row, &raw_weights(&joints, &weights, i)?) {
            return Err("Raw source/canonical skin influence mismatch".into());
        }
        let js = joints.u16_4(i).map_err(|e| e.to_string())?.map(u32::from);
        let ws = std::array::from_fn(|k| match &weights {
            Accessor::Float(v) => f64::from(v[i * 4 + k]),
            Accessor::U8(v) => f64::from(v[i * 4 + k]) / 255.,
            Accessor::U16(v) => f64::from(v[i * 4 + k]) / 65535.,
            _ => f64::NAN,
        });
        source.push(SkinVertex {
            joints: js,
            weights: ws,
        });
    }
    let (training, held_out) = crate::retarget_seam_metrics::reconciliation_palettes(owner, bakes)?;
    let proposal = propose_seam_reconciliation(&ReconcileInput {
        positions: &s.p.positions,
        indices: &indices,
        source: &source,
        seam_groups: groups,
        paired_seam_endpoints: &pairs,
        editable,
        training: &training,
        held_out: &held_out,
        iterations,
    })
    .map_err(|e| format!("Reconciliation solver: {e:?}"))?;
    if proposal.status != ReconcileStatus::EligibleForReview {
        return Ok(ReconciledAttempt::Refused(Box::new(proposal)));
    }
    if proposal
        .edits
        .iter()
        .map(|(id, _)| *id)
        .collect::<BTreeSet<_>>()
        != edited
        || proposal.edits.len() != edited.len()
    {
        return Err("Reconciliation changed edit scope".into());
    }
    // The pure solver derived support from exact source rows and adjacency;
    // independent global selected-region support check prevents unrelated slots.
    let support = edited
        .iter()
        .flat_map(|&id| s.weights.rows[id as usize].iter())
        .filter(|w| w.weight > 0.)
        .map(|w| w.joint_slot)
        .collect::<BTreeSet<_>>();
    for (id, row) in &proposal.edits {
        if row
            .joints
            .iter()
            .zip(row.weights)
            .any(|(j, w)| w > 0. && !support.contains(j))
        {
            return Err("Reconciliation introduced unrelated source slot".into());
        }
        encode_row(
            &mut joints,
            &mut weights,
            *id as usize,
            row,
            skin.joints.len(),
        )?;
    }
    let expected = PrimitiveInfluences {
        primitive: s.weights.primitive,
        rows: (0..n)
            .map(|i| raw_weights(&joints, &weights, i))
            .collect::<Result<Vec<_>, _>>()?,
    };
    for (i, row) in expected.rows.iter().enumerate() {
        if !edited.contains(&(i as u32)) && !rows_equal(row, &s.weights.rows[i]) {
            return Err("Reconciliation changed anchor row".into());
        }
    }
    for g in groups {
        if g.iter()
            .any(|&id| !rows_equal(&expected.rows[id as usize], &expected.rows[g[0] as usize]))
        {
            return Err("Serialization broke selected seam equality".into());
        }
    }
    drop(original);
    let (mut doc, mut bin) =
        m2m_glb::materialize_contained_glb(&bytes, LIMIT).map_err(|e| e.to_string())?;
    drop(bytes);
    let before = doc.clone();
    let original_bin_len = bin.len();
    let original_bin_sha = sha(&bin);
    let new_joints = append_rows(
        &mut doc,
        &mut bin,
        joint_id,
        joints,
        &BTreeAuthority::new(),
        n,
    )?;
    let new_weights = append_rows(
        &mut doc,
        &mut bin,
        weight_id,
        weights,
        &BTreeAuthority::new(),
        n,
    )?;
    let a = &mut doc["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"];
    a["JOINTS_0"] = json!(new_joints);
    a["WEIGHTS_0"] = json!(new_weights);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let preview_bytes = crate::full_glb_export::encode(&doc, &bin)?;
    if preview_bytes.len() > LIMIT {
        return Err("Reconciliation private GLB exceeds bound".into());
    }
    let mut restored = doc;
    restored["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"]["JOINTS_0"] =
        json!(joint_id);
    restored["meshes"][scope.mesh]["primitives"][scope.mesh_primitive]["attributes"]["WEIGHTS_0"] =
        json!(weight_id);
    for k in ["accessors", "bufferViews"] {
        restored[k]
            .as_array_mut()
            .ok_or("Preview metadata missing")?
            .truncate(before[k].as_array().ok_or("Source metadata missing")?.len());
    }
    restored["buffers"][0]["byteLength"] = before["buffers"][0]["byteLength"].clone();
    if restored != before
        || crate::full_glb_export::binary(&preview_bytes)?
            .get(..original_bin_len)
            .is_none_or(|p| sha(p) != original_bin_sha)
    {
        return Err("Reconciliation changed non-influence source content".into());
    }
    let decoded = m2m_glb_scene::decode(&preview_bytes, &desktop_glb_limits())
        .map_err(|e| format!("Reconciled private decode: {e}"))?;
    let p = &decoded.scene().primitives[scope.primitive];
    let rows = decoded.scene().bindings[scope.binding]
        .influences
        .iter()
        .find(|r| r.primitive.index() == scope.primitive)
        .ok_or("Decoded influence scope absent")?;
    if p.positions != s.p.positions
        || p.corner_to_position != s.p.corner_to_position
        || p.triangles != s.p.triangles
        || rows.rows.len() != expected.rows.len()
        || rows
            .rows
            .iter()
            .zip(&expected.rows)
            .any(|(a, b)| !rows_equal(a, b))
    {
        return Err("Reconciled private roundtrip changed geometry or serialized row".into());
    }
    Ok(ReconciledAttempt::Candidate(Box::new(
        ReconciledSeamPreview {
            preview: SeamPreview {
                source_scope: scope.clone(),
                preview_sha256: sha(&preview_bytes),
                private: PrivateClip::new(&preview_bytes)?,
            },
            editable: editable.to_vec(),
            expected,
            proposal,
        },
    )))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edited_rows_quantize_without_touching_anchors() {
        let row = SkinVertex {
            joints: [1, 2, 3, 1],
            weights: [0.3, 0.2, 0.5, 0.],
        };
        for mut w in [
            Accessor::U8(vec![255, 0, 0, 0, 0, 255, 0, 0]),
            Accessor::U16(vec![65535, 0, 0, 0, 0, 65535, 0, 0]),
            Accessor::Float(vec![1., 0., 0., 0., 0., 1., 0., 0.]),
        ] {
            let mut j = Accessor::U8(vec![0, 0, 0, 0, 1, 2, 3, 0]);
            let anchor = raw_weights(&j, &w, 0).unwrap();
            encode_row(&mut j, &mut w, 1, &row, 4).unwrap();
            assert!(rows_equal(&anchor, &raw_weights(&j, &w, 0).unwrap()));
            let new = raw_weights(&j, &w, 1).unwrap();
            assert_eq!(new.len(), 3);
            assert!((new.iter().map(|i| i.weight).sum::<f64>() - 1.).abs() < 1e-6);
            assert!(encode_row(
                &mut j,
                &mut w,
                1,
                &SkinVertex {
                    joints: [1, 1, 0, 0],
                    weights: [0.5, 0.5, 0., 0.]
                },
                4
            )
            .is_err());
        }
    }
}
