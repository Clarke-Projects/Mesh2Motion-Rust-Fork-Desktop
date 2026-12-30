//! Comparative quality gate for a private seam preview, using actual source
//! geometry/weights and the existing native Retarget sampler and skin palette.
//! No commits, GUI/MCP mutation, automatic weight authority or source writes.
use crate::{
    import_scene::{ImportedModel, SourceScene},
    retarget::{NativeRetarget, RetargetBake},
    retarget_seam_review::{seam_scopes, ReconciledSeamPreview, SeamPreview, SeamScope},
};
use m2m_document::EvaluatedValue;
use m2m_scene::{
    compare_seam_frame, plan_seam_metrics, preview_linear_skin_seams, Affine64, NodeId,
    PrimitiveId, PrimitiveInfluences, SeamChoice, SeamFrameComparison, SeamMetricPlan,
    ValidatedScene,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Material, SkinnedRig};
use std::collections::{BTreeMap, BTreeSet};
const TOLERANCE: f64 = 1e-6;
const WEIGHT_EPSILON: f64 = 1e-5;
const MAX_FRAMES: usize = 4096;
const MAX_DEFORMATIONS: usize = 16_000_000;
const MAX_BAKES: usize = 16;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparativeQuality {
    /// Any locally stretched/compressed edge or seam endpoint worsened beyond
    /// declared epsilon at any sampled pose. Candidate must not be accepted.
    RefusedWorsened,
    RefusedNoMeasuredImprovement,
    /// Neither approval nor continuous-time certification. Explicit owner
    /// review remains necessary; no automatic commit action is supplied.
    EligibleForOwnerReview,
}
#[derive(Clone, Debug)]
pub struct TimedComparison {
    pub time: f64,
    pub comparison: SeamFrameComparison,
}
#[derive(Clone, Debug)]
pub struct ClipComparison {
    pub name: String,
    pub authored_source: bool,
    pub duration: f64,
    pub samples: Vec<TimedComparison>,
}
#[derive(Clone, Debug)]
pub struct NativeSeamComparison {
    pub source_scope: SeamScope,
    pub preview_sha256: String,
    pub paired_edges: usize,
    pub local_paired_edges: usize,
    pub local_edges: usize,
    pub short_local_edges: usize,
    pub total_samples: usize,
    pub clips: Vec<ClipComparison>,
    pub quality: ComparativeQuality,
    pub worsened_gap_pairs: usize,
    pub worsened_stretch_edges: usize,
    pub worsened_compression_edges: usize,
    pub worsened_short_edges: usize,
}
fn scene(model: &ImportedModel) -> Result<&ValidatedScene, String> {
    match &model.source {
        SourceScene::Glb(scene) => Ok(scene),
        _ => Err("Comparative seam metrics require canonical GLB".into()),
    }
}
fn weights<'a>(
    s: &'a ValidatedScene,
    scope: &SeamScope,
) -> Result<&'a PrimitiveInfluences, String> {
    let b = s
        .scene()
        .bindings
        .get(scope.binding)
        .ok_or("Unknown source binding")?;
    if !b.deformation.is_linear_normalized() {
        return Err("Only normalized-linear comparative seam metrics qualified".into());
    }
    b.influences
        .iter()
        .find(|r| r.primitive.index() == scope.primitive)
        .ok_or("Source influence table missing".into())
}
fn same_rows(a: &PrimitiveInfluences, b: &PrimitiveInfluences) -> bool {
    a.rows.len() == b.rows.len()
        && a.rows.iter().zip(&b.rows).all(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| {
                    x.joint_slot == y.joint_slot && x.weight.to_bits() == y.weight.to_bits()
                })
        })
}
fn same_graph(a: &SkinnedRig, b: &SkinnedRig) -> bool {
    a.joint_nodes == b.joint_nodes
        && a.joint_names == b.joint_names
        && a.inverse_bind == b.inverse_bind
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|(a, b)| {
            a.name == b.name
                && a.translation == b.translation
                && a.rotation == b.rotation
                && a.scale == b.scale
                && a.children == b.children
        })
        && a.animation.is_none()
        && b.animation.is_none()
}
/// Skeleton-only view of the actual native rig to avoid duplicating texture
/// and mesh allocations. Only actual nodes, joint IDs, and inverse binds are
/// passed to the existing native pose/palette functions; actual canonical
/// geometry and exact influence rows are evaluated independently below.
pub(crate) fn palette_holder(r: &SkinnedRig) -> SkinnedRig {
    SkinnedRig {
        vertices: vec![],
        indices: vec![],
        primitive_count: r.primitive_count,
        mesh_count: r.mesh_count,
        material: Material {
            phong: None,
            opaque_layers: vec![],
            base_color_factor: r.material.base_color_factor,
            base_color_texture: None,
            pbr_maps: std::array::from_fn(|_| None),
            pbr: None,
            double_sided: r.material.double_sided,
        },
        material_parts: vec![],
        joint_names: r.joint_names.clone(),
        joint_nodes: r.joint_nodes.clone(),
        inverse_bind: r.inverse_bind.clone(),
        nodes: r.nodes.clone(),
        animation: None,
    }
}
pub(crate) fn palette(
    holder: &mut SkinnedRig,
    rig: &SkinnedRig,
    rows: &[EvaluatedValue],
) -> Result<Vec<Affine64>, String> {
    holder.nodes.clone_from(&rig.nodes);
    crate::viewport::apply_document_pose(holder, rows)?;
    let result = holder.skin_matrices(0.);
    if result.len() != rig.joint_nodes.len() || result.iter().flatten().any(|v| !v.is_finite()) {
        return Err("Invalid native skin palette".into());
    }
    Ok(result
        .into_iter()
        .map(|m| Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(m[i]))))
        .collect())
}
type SeamPalettes = Vec<Vec<m2m_skin_core::seam_reconcile::SeamSkinMatrix>>;
/// Actual bounded training/held-out palettes. No caller-supplied numeric data.
/// Full native metric schedule is still required after serialization.
pub(crate) fn reconciliation_palettes(
    owner: &NativeRetarget,
    bakes: &[&RetargetBake],
) -> Result<(SeamPalettes, SeamPalettes), String> {
    if owner.source_animation.is_some() || bakes.is_empty() || bakes.len() > 16 {
        return Err("Reconciliation requires 1–16 static-geometry native bakes".into());
    }
    let source = scene(&owner.model)?;
    if owner.original_skeletal_takes.len() != source.scene().clips.len()
        || (owner.original_skeletal_takes.len() + bakes.len()) * 3 > 64
    {
        return Err("Reconciliation actual take inventory exceeds bound or differs".into());
    }
    let mut holder = palette_holder(&owner.target);
    let mut training = Vec::new();
    let mut held = Vec::new();
    let mut take = |duration: f64,
                    sample: &dyn Fn(f64) -> Result<Vec<EvaluatedValue>, String>|
     -> Result<(), String> {
        if !duration.is_finite() || duration < 0. {
            return Err("Invalid reconciliation take duration".into());
        }
        for (f, dst) in [(0., &mut training), (0.5, &mut held)] {
            // distinct time fractions, endpoints included in training
            let fractions = if f == 0. {
                [0., 0.5, 1.]
            } else {
                [0.25, 0.375, 0.75]
            };
            for frac in fractions {
                dst.push(
                    palette(&mut holder, &owner.target, &sample(duration * frac)?)?
                        .into_iter()
                        .map(|m| m.0)
                        .collect(),
                );
            }
        }
        Ok(())
    };
    for a in &owner.original_skeletal_takes {
        if a.refusal().is_some() {
            return Err(format!("Original reconciliation take {} refused", a.name));
        }
        take(a.duration, &|t| a.sample(t))?;
    }
    for a in bakes {
        if a.clip.rig != owner.trusted.rig {
            return Err("Reconciliation bake target differs".into());
        }
        take(a.clip.duration_seconds, &|t| a.sample(t))?;
    }
    Ok((training, held))
}
pub(crate) fn points(
    plan: &SeamMetricPlan,
    rest: &[[f64; 3]],
    weights: &PrimitiveInfluences,
    palette: &[Affine64],
) -> Result<BTreeMap<usize, [f64; 3]>, String> {
    plan.required_points
        .iter()
        .map(|&i| {
            let p = *rest.get(i).ok_or("Metric source point missing")?;
            let row = weights
                .rows
                .get(i)
                .ok_or("Metric source weight row missing")?;
            let mut out = [0.; 3];
            for v in row {
                let m = palette
                    .get(v.joint_slot as usize)
                    .ok_or("Metric source joint slot absent from actual native palette")?;
                let value = m.transform_point(p);
                for k in 0..3 {
                    out[k] += v.weight * value[k];
                }
            }
            if out.iter().any(|v| !v.is_finite()) {
                return Err("Nonfinite actual deformed point".into());
            }
            Ok((i, out))
        })
        .collect()
}
pub(crate) fn schedule(duration: f64, keys: impl Iterator<Item = f64>) -> Result<Vec<f64>, String> {
    if !duration.is_finite() || duration < 0. {
        return Err("Invalid clip duration".into());
    }
    let mut times = m2m_document::frame_times(duration, 30.)
        .map_err(|e| format!("Metric frame schedule: {e:?}"))?
        .into_iter()
        .map(|v| f64::from(v).min(duration))
        .collect::<Vec<_>>();
    if times.len() > MAX_FRAMES {
        return Err("Metric frame budget exceeded".into());
    }
    times.extend([0., duration]);
    for t in keys {
        if !t.is_finite() || t < 0. || t > duration + 1e-5 {
            return Err("Clip key outside metric duration".into());
        }
        if times.len() >= MAX_FRAMES * 8 {
            return Err("Metric raw key budget exceeded".into());
        }
        times.push(t.min(duration));
    }
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| *a == *b);
    if times.len() > MAX_FRAMES {
        return Err("Metric frame budget exceeded".into());
    }
    Ok(times)
}
struct MetricEvaluation<'a> {
    rig: &'a SkinnedRig,
    holder: SkinnedRig,
    plan: &'a SeamMetricPlan,
    rest: &'a [[f64; 3]],
    old: &'a PrimitiveInfluences,
    new: &'a PrimitiveInfluences,
    total_samples: usize,
}
impl MetricEvaluation<'_> {
    fn clip(
        &mut self,
        name: String,
        authored_source: bool,
        duration: f64,
        times: Vec<f64>,
        before: impl Fn(f64) -> Result<Vec<EvaluatedValue>, String>,
        after: impl Fn(f64) -> Result<Vec<EvaluatedValue>, String>,
    ) -> Result<ClipComparison, String> {
        self.total_samples = self
            .total_samples
            .checked_add(times.len())
            .ok_or("Metric sample extent overflow")?;
        if self.total_samples > MAX_FRAMES
            || self
                .total_samples
                .checked_mul(self.plan.required_points.len())
                .and_then(|n| n.checked_mul(2))
                .is_none_or(|n| n > MAX_DEFORMATIONS)
        {
            return Err(
                "Comparative metric work budget exceeded; narrow selection or clip set".into(),
            );
        }
        let mut samples = Vec::with_capacity(times.len());
        for time in times {
            let a = before(time)?;
            let b = after(time)?;
            if a != b {
                return Err(format!("Preview changed sampled target pose in {name} at {time}; weight-only comparison not qualified"));
            }
            let palette = palette(&mut self.holder, self.rig, &a)?;
            let x = points(self.plan, self.rest, self.old, &palette)?;
            let y = points(self.plan, self.rest, self.new, &palette)?;
            let comparison =
                compare_seam_frame(self.plan, &x, &y).map_err(|e| format!("Seam metric: {e:?}"))?;
            samples.push(TimedComparison { time, comparison });
        }
        Ok(ClipComparison {
            name,
            authored_source,
            duration,
            samples,
        })
    }
}
/// Compare all original source skeletal clips and caller-selected actual
/// before/after Retarget bakes (not synthetic motion). Verify the private
/// candidate is the same exact source scope with solely the selected
/// authoritative rows changed. A changed bake/pose or unsupported source
/// clip is a refusal, never silently skipped. Sampling includes all authored
/// key times plus 30 Hz and endpoints; no continuous-time certification.
pub fn compare_native_seam_preview(
    owner: &NativeRetarget,
    candidate: &NativeRetarget,
    preview: &SeamPreview,
    choices: &[SeamChoice],
    bakes: &[(&RetargetBake, &RetargetBake)],
) -> Result<NativeSeamComparison, String> {
    compare_native_seam_rows(
        owner,
        candidate,
        preview,
        MetricRowAuthority::Literal(choices),
        bakes,
    )
}
/// Exact post-serialization comparison of the private arbitrary-row candidate.
/// All editable points, including neighborhood points, participate in metrics.
pub fn compare_native_reconciled_preview(
    owner: &NativeRetarget,
    candidate: &NativeRetarget,
    preview: &ReconciledSeamPreview,
    bakes: &[(&RetargetBake, &RetargetBake)],
) -> Result<NativeSeamComparison, String> {
    compare_native_seam_rows(
        owner,
        candidate,
        preview.preview(),
        MetricRowAuthority::Reconciled(preview),
        bakes,
    )
}
enum MetricRowAuthority<'a> {
    Literal(&'a [SeamChoice]),
    Reconciled(&'a ReconciledSeamPreview),
}
fn compare_native_seam_rows(
    owner: &NativeRetarget,
    candidate: &NativeRetarget,
    preview: &SeamPreview,
    authority: MetricRowAuthority<'_>,
    bakes: &[(&RetargetBake, &RetargetBake)],
) -> Result<NativeSeamComparison, String> {
    if bakes.is_empty() || bakes.len() > MAX_BAKES {
        return Err("Select 1–16 actual Retarget bakes for comparative review".into());
    }
    let scope = &preview.source_scope;
    if !seam_scopes(&owner.model)?.contains(scope) {
        return Err("Original source seam scope is stale".into());
    }
    let mut candidate_scope = scope.clone();
    candidate_scope.source_sha256 = preview.preview_sha256.clone();
    if !seam_scopes(&candidate.model)?.contains(&candidate_scope) {
        return Err("Candidate is not the exact private seam-preview source".into());
    }
    if owner.trusted.rig.fingerprint != candidate.trusted.rig.fingerprint
        || !same_graph(&owner.target, &candidate.target)
    {
        return Err("Preview changed actual native rig graph/bind palette".into());
    }
    if owner.source_animation.is_some() || candidate.source_animation.is_some() {
        return Err("Dynamic morph/source-node animation needs a separate exact metric evaluator; no clip is skipped".into());
    }
    let old_scene = scene(&owner.model)?;
    let new_scene = scene(&candidate.model)?;
    let old = weights(old_scene, scope)?;
    let new = weights(new_scene, scope)?;
    let p = old_scene
        .scene()
        .primitives
        .get(scope.primitive)
        .ok_or("Metric primitive missing")?;
    let q = new_scene
        .scene()
        .primitives
        .get(scope.primitive)
        .ok_or("Candidate metric primitive missing")?;
    if p.positions != q.positions
        || p.corner_to_position != q.corner_to_position
        || p.triangles != q.triangles
    {
        return Err("Private candidate changed actual source geometry".into());
    }
    let b = &old_scene.scene().bindings[scope.binding];
    let skin = &old_scene.scene().skins[b.skin.index()];
    if skin
        .joints
        .iter()
        .map(|n| n.index())
        .ne(owner.target.joint_nodes.iter().copied())
    {
        return Err("Canonical source joint slots differ from native palette".into());
    }
    let selected = match authority {
        MetricRowAuthority::Literal(choices) => {
            let expected = preview_linear_skin_seams(
                p,
                old,
                &b.deformation,
                TOLERANCE,
                WEIGHT_EPSILON,
                choices,
                4,
            )
            .map_err(|e| format!("Metric authority preview: {e:?}"))?;
            if !same_rows(&expected, new) {
                return Err("Candidate weights differ from exact reviewed authority rows".into());
            }
            choices
                .iter()
                .flat_map(|c| c.positions.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        }
        MetricRowAuthority::Reconciled(candidate) => {
            if !same_rows(candidate.expected(), new) {
                return Err(
                    "Candidate weights differ from verified serialized reconciliation rows".into(),
                );
            }
            candidate.editable().to_vec()
        }
    };
    let node = NodeId::new(u32::try_from(scope.node).map_err(|_| "Metric node range")?);
    let id =
        PrimitiveId::new(u32::try_from(scope.primitive).map_err(|_| "Metric primitive range")?);
    let rest = (0..p.positions.len())
        .map(|i| {
            old_scene
                .morph_point(node, id, i)
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (i, &point) in rest.iter().enumerate() {
        if new_scene
            .morph_point(node, id, i)
            .map_err(|e| e.to_string())?
            != point
        {
            return Err("Candidate changed source default morph geometry".into());
        }
    }
    let plan = plan_seam_metrics(p, &rest, &selected, TOLERANCE)
        .map_err(|e| format!("Seam metric plan: {e:?}"))?;
    let mut evaluation = MetricEvaluation {
        rig: &owner.target,
        holder: palette_holder(&owner.target),
        plan: &plan,
        rest: &rest,
        old,
        new,
        total_samples: 0,
    };
    let mut clips = Vec::new();
    if owner.original_skeletal_takes.len() != old_scene.scene().clips.len()
        || candidate.original_skeletal_takes.len() != owner.original_skeletal_takes.len()
    {
        return Err("Original clip inventory unavailable for exact comparison".into());
    }
    for (i, (a, b)) in owner
        .original_skeletal_takes
        .iter()
        .zip(&candidate.original_skeletal_takes)
        .enumerate()
    {
        if a.name != b.name
            || a.duration != b.duration
            || a.track_count != b.track_count
            || a.refusal().is_some()
            || b.refusal().is_some()
        {
            return Err(format!(
                "Original take {} cannot be compared exactly",
                a.name
            ));
        }
        let mut keys = Vec::new();
        for channel in &old_scene.scene().clips[i].channels {
            use m2m_scene::ChannelValue;
            match &channel.values {
                ChannelValue::Translation(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                ChannelValue::Rotation(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                ChannelValue::Scale(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                ChannelValue::MorphWeights(_) => {
                    return Err("Dynamic morph clip metric route not qualified".into())
                }
            }
        }
        // Deduplicate repeated key times from all bones before bounded union.
        keys.sort_by(f64::total_cmp);
        keys.dedup_by(|a, b| *a == *b);
        let times = schedule(a.duration, keys.into_iter())?;
        clips.push(evaluation.clip(
            a.name.clone(),
            true,
            a.duration,
            times,
            |t| a.sample(t),
            |t| b.sample(t),
        )?);
    }
    for (a, b) in bakes {
        if a.clip.name != b.clip.name
            || a.clip.duration_seconds != b.clip.duration_seconds
            || a.clip.rig != b.clip.rig
            || a.clip.rig != owner.trusted.rig
        {
            return Err(
                "Selected Retarget bakes do not share exact target identity/name/duration".into(),
            );
        }
        let mut keys = a
            .clip
            .tracks
            .iter()
            .chain(&b.clip.tracks)
            .flat_map(|t| t.times.iter().map(|&v| f64::from(v)))
            .collect::<Vec<_>>();
        keys.sort_by(f64::total_cmp);
        keys.dedup_by(|a, b| *a == *b);
        let times = schedule(a.clip.duration_seconds, keys.into_iter())?;
        clips.push(evaluation.clip(
            a.clip.name.clone(),
            false,
            a.clip.duration_seconds,
            times,
            |t| a.sample(t),
            |t| b.sample(t),
        )?);
    }
    let (mut wg, mut ws, mut wc, mut wshort, mut improved) = (0, 0, 0, 0, 0);
    for f in clips.iter().flat_map(|c| &c.samples) {
        wg += f.comparison.worsened_gap_pairs;
        ws += f.comparison.worsened_stretch_edges;
        wc += f.comparison.worsened_compression_edges;
        wshort += f.comparison.worsened_short_edges;
        improved += f.comparison.improved_local_gap_pairs;
    }
    let quality = if wg + ws + wc + wshort > 0 {
        ComparativeQuality::RefusedWorsened
    } else if improved == 0 {
        ComparativeQuality::RefusedNoMeasuredImprovement
    } else {
        ComparativeQuality::EligibleForOwnerReview
    };
    Ok(NativeSeamComparison {
        source_scope: scope.clone(),
        preview_sha256: preview.preview_sha256.clone(),
        paired_edges: plan.paired_edges.len(),
        local_paired_edges: plan.local_paired_edges.len(),
        local_edges: plan.local_edges.len(),
        short_local_edges: plan.short_local_edges,
        total_samples: evaluation.total_samples,
        clips,
        quality,
        worsened_gap_pairs: wg,
        worsened_stretch_edges: ws,
        worsened_compression_edges: wc,
        worsened_short_edges: wshort,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_key_and_endpoint_schedule_with_bounded_domain() {
        let t = schedule(0.11, [0.012, 0.11].into_iter()).unwrap();
        assert_eq!(t[0], 0.);
        assert_eq!(*t.last().unwrap(), 0.11);
        assert!(t.contains(&0.012));
        assert!(t.windows(2).all(|p| p[0] < p[1]));
        assert!(schedule(0.11, [0.2].into_iter()).is_err());
    }
}
