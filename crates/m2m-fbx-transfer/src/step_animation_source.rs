//! Exact source-domain uniform constant-previous animation planning.
//! No bake flag coercion: match each public source curve to its authored
//! connection, retain integer FBX tick boundaries, evaluate complete poses,
//! and prove the interval holds before giving a caller an exact STEP plan.
//! Mixed/cubic/constant-next source remains a precise refusal, not a resample;
//! true per-property STEP/LINEAR coexistence across separate channels is
//! planned by [`plan_per_property`] (channel-level typed refusals included).
use crate::TransferError;
use fbx_rs::{ExtrapolationMode, Interpolation, Transform};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{Diagnostic, EdgeKind, SourceId};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, TransferError>;
const TICKS_PER_SECOND: f64 = 46_186_158_000.;
const MAX_KEYS: usize = 250_000;
const MAX_EVALUATION_WORK: usize = 20_000_000;
#[derive(Debug)]
pub struct StepSourcePlan {
    pub name: String,
    /// Exact authored tick boundaries, including the take endpoints.
    pub ticks: Vec<i64>,
    pub times: Vec<f64>,
    pub duration: f64,
    /// Source scene node indexes; each sample is the complete evaluated
    /// transform for that node. Includes indirectly affected helper nodes.
    pub nodes: Vec<StepNodeSamples>,
    pub authored_curves: usize,
    pub authored_keys: usize,
}
#[derive(Debug)]
pub struct StepNodeSamples {
    pub node: usize,
    pub samples: Vec<Transform>,
}
fn invalid<T>(why: &'static str) -> Result<T> {
    Err(TransferError::Invalid(why))
}
fn unsupported<T>(why: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(why))
}
fn seconds(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_SECOND
}
fn tick(time: f64) -> Result<i64> {
    let v = time * TICKS_PER_SECOND;
    if !v.is_finite() || v.abs() >= (1u64 << 53) as f64 {
        return unsupported("STEP take exceeds exact tick domain");
    }
    let k = v.round() as i64;
    if (seconds(k) - time).abs() > 0.25 / TICKS_PER_SECOND {
        return unsupported("STEP take boundary not on FBX tick");
    }
    Ok(k)
}
fn equivalent(a: Transform, b: Transform) -> bool {
    let near = |x: &[f64], y: &[f64]| {
        x.iter()
            .zip(y)
            .all(|(x, y)| x.is_finite() && y.is_finite() && (x - y).abs() <= 1e-10)
    };
    (near(&a.rotation, &b.rotation) || near(&a.rotation, &b.rotation.map(|v| -v)))
        && near(&a.translation, &b.translation)
        && near(&a.scale, &b.scale)
}
/// None means no constant-previous interval was authored in this take.
/// If any is authored, every varying curve must be constant-previous and
/// every actual local transform must remain constant throughout its interval.
pub fn plan_uniform_step(d: &Diagnostic, stack_index: usize) -> Result<Option<StepSourcePlan>> {
    let s = &d.scene;
    let stack = s
        .animation_stacks()
        .get(stack_index)
        .ok_or(TransferError::Invalid("STEP stack index"))?;
    let layers = stack
        .layers
        .iter()
        .map(|&i| {
            s.animation_layers()
                .get(i)
                .ok_or(TransferError::Invalid("STEP layer index"))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut previous = false;
    let mut next = false;
    let mut other = false;
    for layer in &layers {
        for binding in &layer.bindings {
            let value = s
                .animation_values()
                .get(binding.value)
                .ok_or(TransferError::Invalid("STEP animation value index"))?;
            for &curve in value.curves.iter().flatten() {
                let curve = s
                    .animation_curves()
                    .get(curve)
                    .ok_or(TransferError::Invalid("STEP curve index"))?;
                for key in curve.keys.iter().take(curve.keys.len().saturating_sub(1)) {
                    match key.interpolation {
                        Interpolation::ConstantPrevious => previous = true,
                        Interpolation::ConstantNext => next = true,
                        _ => other = true,
                    }
                }
            }
        }
    }
    if next {
        return unsupported("constant-next STEP interpolation");
    }
    if !previous {
        return Ok(None);
    }
    if other {
        return unsupported("mixed or non-previous STEP interpolation");
    }
    let [layer] = layers.as_slice() else {
        return unsupported("multiple STEP animation layers");
    };
    if layer.weight_is_animated || !layer.weight.is_finite() {
        return unsupported("animated STEP layer weight");
    }
    let begin = tick(stack.time_begin)?;
    let end = tick(stack.time_end)?;
    if begin >= end || layer.bindings.is_empty() {
        return invalid("STEP take range");
    }
    let mut ticks = BTreeSet::from([begin, end]);
    let objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    let mut seen_values = BTreeSet::new();
    let mut seen_curves = BTreeSet::new();
    let mut authored_keys = 0usize;
    for binding in &layer.bindings {
        if !matches!(
            binding.property.as_slice(),
            b"Lcl Translation" | b"Lcl Rotation" | b"Lcl Scaling"
        ) {
            return unsupported("nontransform STEP property");
        }
        let value = &s.animation_values()[binding.value];
        let value_id = SourceId(value.source_id);
        let target = SourceId(binding.source_id);
        if !seen_values.insert((target, binding.property.clone()))
            || d.tracks
                .iter()
                .filter(|t| {
                    t.layer == SourceId(layer.source_id)
                        && t.target == target
                        && t.value == value_id
                        && t.property == binding.property
                        && t.target_node.is_some_and(|n| n > 0)
                })
                .count()
                != 1
        {
            return invalid("STEP source binding identity");
        }
        for (axis, curve) in value.curves.iter().enumerate() {
            let Some(curve) = curve else { continue };
            let curve = &s.animation_curves()[*curve];
            let curve_id = SourceId(curve.source_id);
            let name = [b"d|X", b"d|Y", b"d|Z"][axis];
            if !seen_curves.insert(curve_id)
                || objects
                    .get(&curve_id)
                    .is_none_or(|o| o.kind != b"AnimationCurve")
                || d.evidence
                    .edges
                    .iter()
                    .filter(|e| {
                        e.from == curve_id
                            && e.to == value_id
                            && matches!(&e.kind, EdgeKind::Property(p) if p == name)
                    })
                    .count()
                    != 1
            {
                return invalid("STEP source curve identity");
            }
            if curve.pre_extrapolation.mode != ExtrapolationMode::Constant
                || curve.post_extrapolation.mode != ExtrapolationMode::Constant
            {
                return unsupported("nonconstant STEP extrapolation");
            }
            authored_keys = authored_keys
                .checked_add(curve.keys.len())
                .filter(|n| *n <= MAX_KEYS)
                .ok_or(TransferError::ResourceLimit)?;
            let mut last = None;
            for k in &curve.keys {
                if k.ticks.unsigned_abs() >= 1u64 << 53
                    || k.time != seconds(k.ticks)
                    || !k.value.is_finite()
                    || last.is_some_and(|v| v >= k.ticks)
                {
                    return invalid("STEP source key ticks");
                }
                last = Some(k.ticks);
                if (begin..=end).contains(&k.ticks) {
                    ticks.insert(k.ticks);
                }
            }
        }
    }
    let ticks = ticks.into_iter().collect::<Vec<_>>();
    let nodes_count = s
        .nodes()
        .len()
        .checked_sub(1)
        .ok_or(TransferError::Invalid("STEP node inventory"))?;
    if nodes_count == 0
        || nodes_count
            .checked_mul(ticks.len())
            .and_then(|n| n.checked_mul(3))
            .is_none_or(|n| n > MAX_KEYS)
    {
        return Err(TransferError::ResourceLimit);
    }
    if (s.nodes().len() + layer.bindings.len())
        .checked_mul(ticks.len())
        .and_then(|n| n.checked_mul(2))
        .is_none_or(|n| n > MAX_EVALUATION_WORK)
    {
        return Err(TransferError::ResourceLimit);
    }
    let times = ticks
        .iter()
        .map(|&t| seconds(t) - stack.time_begin)
        .collect::<Vec<_>>();
    if times.windows(2).any(|w| (w[0] as f32) >= (w[1] as f32)) {
        return unsupported("STEP key collision at host time precision");
    }
    let mut nodes = (1..s.nodes().len())
        .map(|node| StepNodeSamples {
            node,
            samples: Vec::with_capacity(ticks.len()),
        })
        .collect::<Vec<_>>();
    for (i, &t) in ticks.iter().enumerate() {
        let source = s
            .evaluate(Some(stack_index), seconds(t))
            .map_err(|_| TransferError::Unsupported("STEP source evaluation"))?;
        if source.nodes.len() != s.nodes().len() {
            return invalid("STEP evaluated node inventory");
        }
        let middle = ticks
            .get(i + 1)
            .map(|&next| {
                let time = seconds(t) + (seconds(next) - seconds(t)) * 0.5;
                s.evaluate(Some(stack_index), time)
                    .map_err(|_| TransferError::Unsupported("STEP interval evaluation"))
            })
            .transpose()?;
        for entry in &mut nodes {
            let pose = source.nodes[entry.node].local_transform;
            if !equivalent(pose, pose)
                || middle
                    .as_ref()
                    .is_some_and(|m| !equivalent(pose, m.nodes[entry.node].local_transform))
            {
                return unsupported("STEP source interval does not hold pose");
            }
            entry.samples.push(pose);
        }
    }
    Ok(Some(StepSourcePlan {
        name: stack.name.clone(),
        ticks,
        times,
        duration: stack.time_end - stack.time_begin,
        nodes,
        authored_curves: seen_curves.len(),
        authored_keys,
    }))
}
/// Per-property channel interpolation classification for mixed sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMode {
    Step,
    Linear,
}

/// Pure classifier for ONE property channel's governing-key modes (the keys
/// that govern an interval: every key but each curve's last, across all
/// present component axes). A channel is losslessly representable only when
/// every governing mode agrees on one family:
/// - all constant-previous -> [`ChannelMode::Step`]
/// - all linear -> [`ChannelMode::Linear`]
///
/// Everything else is a TYPED refusal, never a silent bake or coercion:
/// - constant-next anywhere: holds the NEXT value between keys, which has no
///   m2m Track counterpart;
/// - cubic anywhere: Bézier handles would be dropped (lossy);
/// - mixed within the channel (per-key or per-axis): one Track carries one
///   mode, so per-key/per-axis mixing cannot survive the transfer.
pub fn classify_channel_modes(modes: &[Interpolation]) -> Result<ChannelMode> {
    if modes.is_empty() {
        return invalid("empty channel mode set");
    }
    let mut step = 0usize;
    let mut linear = 0usize;
    for &mode in modes {
        match mode {
            Interpolation::ConstantPrevious => step += 1,
            Interpolation::Linear => linear += 1,
            Interpolation::ConstantNext => {
                return unsupported("constant-next interpolation not representable");
            }
            Interpolation::Cubic => {
                return unsupported("cubic interpolation not representable");
            }
            // fbx_rs::Interpolation is non_exhaustive: any future variant is
            // likewise not losslessly representable.
            _ => {
                return unsupported("unrecognized interpolation not representable");
            }
        }
    }
    if step > 0 && linear > 0 {
        return unsupported("mixed in-track interpolation not representable");
    }
    if step > 0 {
        Ok(ChannelMode::Step)
    } else {
        Ok(ChannelMode::Linear)
    }
}

/// Axis tick agreement is required: one Track carries one time base, so the
/// present component axes of a channel must author identical key ticks.
fn axis_agreement(axes: &[Option<Vec<i64>>]) -> Result<()> {
    let present: Vec<&Vec<i64>> = axes.iter().filter_map(|x| x.as_ref()).collect();
    if present.windows(2).any(|w| w[0] != w[1]) {
        return unsupported("mixed channel axis tick divergence");
    }
    Ok(())
}

/// One key value at channel width. Translation/scale channels carry the exact
/// authored [f64; 3] scalar components; the rotation channel carries the
/// source-evaluated quaternion [f64; 4] (m2m_scene's ChannelValue::Rotation
/// is Track<4>, and the Euler->quaternion conversion belongs to the source
/// evaluator, never to the transfer).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PerPropertyKey {
    V3([f64; 3]),
    V4([f64; 4]),
}

/// One authored property channel with its exact mode, times and values.
#[derive(Debug)]
pub struct PerPropertyChannel {
    /// Source scene node index (same 1-based domain as [`StepSourcePlan`]).
    pub node: usize,
    /// Source property bytes: b"Lcl Translation" | b"Lcl Rotation" | b"Lcl Scaling".
    pub property: Vec<u8>,
    pub mode: ChannelMode,
    /// Exact channel times (seconds, relative to the stack begin), including
    /// the stack-edge keys; every authored in-range key tick is present
    /// verbatim. Edge keys carry the source-evaluated constant-hold value,
    /// matching the uniform route's faithful take-endpoint convention.
    pub times: Vec<f64>,
    /// One key value per time (width per [`PerPropertyKey`]).
    pub values: Vec<PerPropertyKey>,
}

/// True per-property mixed STEP/LINEAR plan for one take.
#[derive(Debug)]
pub struct PerPropertyPlan {
    pub name: String,
    pub duration: f64,
    pub channels: Vec<PerPropertyChannel>,
    pub authored_curves: usize,
    pub authored_keys: usize,
}

/// True per-property mixed STEP/LINEAR source planning. Mirrors
/// [`plan_uniform_step`]'s binding/curve identity, extrapolation, key-tick and
/// resource gates, but classifies EACH property channel separately: a take
/// whose channels are each purely constant-previous or purely linear yields
/// one plan carrying every channel's exact mode, times and values — separate
/// channels coexist, nothing is resampled or baked. In-channel mixing
/// (per-key or per-axis) and per-axis tick divergence are typed refusals.
/// `None` means no constant-previous interval was authored in this take (the
/// caller keeps its existing ordinary route).
pub fn plan_per_property(d: &Diagnostic, stack_index: usize) -> Result<Option<PerPropertyPlan>> {
    let s = &d.scene;
    let stack = s
        .animation_stacks()
        .get(stack_index)
        .ok_or(TransferError::Invalid("mixed stack index"))?;
    let layers = stack
        .layers
        .iter()
        .map(|&i| {
            s.animation_layers()
                .get(i)
                .ok_or(TransferError::Invalid("mixed layer index"))
        })
        .collect::<Result<Vec<_>>>()?;
    let [layer] = layers.as_slice() else {
        return unsupported("multiple mixed animation layers");
    };
    if layer.weight_is_animated || !layer.weight.is_finite() {
        return unsupported("animated mixed layer weight");
    }
    let begin = tick(stack.time_begin)?;
    let end = tick(stack.time_end)?;
    if begin >= end || layer.bindings.is_empty() {
        return invalid("mixed take range");
    }
    let objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    let mut seen_values = BTreeSet::new();
    let mut seen_curves = BTreeSet::new();
    let mut channels: Vec<PerPropertyChannel> = Vec::new();
    let mut any_previous = false;
    let mut authored_curves = 0usize;
    let mut authored_keys = 0usize;
    for binding in &layer.bindings {
        if !matches!(
            binding.property.as_slice(),
            b"Lcl Translation" | b"Lcl Rotation" | b"Lcl Scaling"
        ) {
            return unsupported("nontransform mixed property");
        }
        let value = &s.animation_values()[binding.value];
        let value_id = SourceId(value.source_id);
        let target = SourceId(binding.source_id);
        let matching = d
            .tracks
            .iter()
            .filter(|t| {
                t.layer == SourceId(layer.source_id)
                    && t.target == target
                    && t.value == value_id
                    && t.property == binding.property
            })
            .collect::<Vec<_>>();
        if !seen_values.insert((target, binding.property.clone()))
            || matching.len() != 1
            || !matching[0].target_node.is_some_and(|n| n > 0)
        {
            return invalid("mixed source binding identity");
        }
        let node = matching[0].target_node.unwrap();
        // Per-axis: governing modes + exact in-range tick/value tables.
        let mut modes: Vec<Interpolation> = Vec::new();
        let mut axis_ticks: [Option<Vec<i64>>; 3] = [None, None, None];
        for (axis, curve) in value.curves.iter().enumerate() {
            let Some(curve) = curve else { continue };
            let curve = &s.animation_curves()[*curve];
            let curve_id = SourceId(curve.source_id);
            let name = [b"d|X", b"d|Y", b"d|Z"][axis];
            if !seen_curves.insert(curve_id)
                || objects
                    .get(&curve_id)
                    .is_none_or(|o| o.kind != b"AnimationCurve")
                || d.evidence
                    .edges
                    .iter()
                    .filter(|e| {
                        e.from == curve_id
                            && e.to == value_id
                            && matches!(&e.kind, EdgeKind::Property(p) if p == name)
                    })
                    .count()
                    != 1
            {
                return invalid("mixed source curve identity");
            }
            if curve.pre_extrapolation.mode != ExtrapolationMode::Constant
                || curve.post_extrapolation.mode != ExtrapolationMode::Constant
            {
                return unsupported("nonconstant mixed extrapolation");
            }
            authored_curves = authored_curves
                .checked_add(1)
                .filter(|n| *n <= MAX_KEYS)
                .ok_or(TransferError::ResourceLimit)?;
            let mut ts = Vec::with_capacity(curve.keys.len());
            let mut last = None;
            for k in &curve.keys {
                if k.ticks.unsigned_abs() >= 1u64 << 53
                    || k.time != seconds(k.ticks)
                    || !k.value.is_finite()
                    || last.is_some_and(|v| v >= k.ticks)
                {
                    return invalid("mixed source key ticks");
                }
                last = Some(k.ticks);
                authored_keys = authored_keys
                    .checked_add(1)
                    .filter(|n| *n <= MAX_KEYS)
                    .ok_or(TransferError::ResourceLimit)?;
                if (begin..=end).contains(&k.ticks) {
                    ts.push(k.ticks);
                }
            }
            // Governing keys only (the last key governs no interval), over the
            // FULL key list — same domain as the uniform planner.
            for k in curve.keys.iter().take(curve.keys.len().saturating_sub(1)) {
                modes.push(k.interpolation);
            }
            axis_ticks[axis] = Some(ts);
        }
        if modes.is_empty() {
            // Binding without any component curve: nothing authored for this
            // property (the source default carries it); no channel.
            continue;
        }
        axis_agreement(&axis_ticks)?;
        let mode = classify_channel_modes(&modes)?;
        if mode == ChannelMode::Step {
            any_previous = true;
        }
        let reference = axis_ticks.iter().flatten().next().expect("modes non-empty");
        let mut all_ticks: BTreeSet<i64> = BTreeSet::from([begin, end]);
        all_ticks.extend(reference.iter().copied());
        let times = all_ticks
            .iter()
            .map(|&t| seconds(t) - stack.time_begin)
            .collect::<Vec<_>>();
        if times.windows(2).any(|w| (w[0] as f32) >= (w[1] as f32)) {
            return unsupported("mixed key collision at host time precision");
        }
        // Value authority: the source's own scene evaluation at EVERY tick —
        // identical to the uniform route's sample authority (same evaluate()
        // call), so both routes emit the same scene-space values for the same
        // source. Authored ticks still carry their exact key times; the scene
        // unit convention (the legacy writer's 0.01 translation scale) is the
        // source's semantics, never the transfer's to undo. Rotation carries
        // the source-evaluated quaternion (Track<4>), translation/scale the
        // evaluated [f64; 3] components.
        let mut values: Vec<PerPropertyKey> = Vec::with_capacity(times.len());
        for &t in all_ticks.iter() {
            let source = s
                .evaluate(Some(stack_index), seconds(t))
                .map_err(|_| TransferError::Unsupported("mixed source evaluation"))?;
            if source.nodes.len() != s.nodes().len() {
                return invalid("mixed evaluated node inventory");
            }
            let pose = &source.nodes[node].local_transform;
            values.push(match binding.property.as_slice() {
                b"Lcl Translation" => PerPropertyKey::V3(pose.translation),
                b"Lcl Rotation" => PerPropertyKey::V4(pose.rotation),
                _ => PerPropertyKey::V3(pose.scale),
            });
        }
        channels.push(PerPropertyChannel {
            node,
            property: binding.property.clone(),
            mode,
            times,
            values,
        });
    }
    if !any_previous {
        // No constant-previous content: not a mixed source (defensive — the
        // uniform planner returns None for such takes before this is reached).
        return Ok(None);
    }
    let total_slots: usize = channels.iter().map(|c| c.times.len()).sum();
    if total_slots.checked_mul(3).is_none_or(|n| n > MAX_KEYS)
        || total_slots
            .checked_mul(s.nodes().len())
            .and_then(|n| n.checked_mul(2))
            .is_none_or(|n| n > MAX_EVALUATION_WORK)
    {
        return Err(TransferError::ResourceLimit);
    }
    if channels.is_empty() {
        return unsupported("mixed source has no playable channels");
    }
    Ok(Some(PerPropertyPlan {
        name: stack.name.clone(),
        duration: stack.time_end - stack.time_begin,
        channels,
        authored_curves,
        authored_keys,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
    #[test]
    fn exact_small_native_writer_step_source() {
        let d = editor_raw::acquire(include_bytes!("../tests/fixtures/one-bone-native-step.fbx"))
            .unwrap();
        let p = plan_uniform_step(&d, 0).unwrap().unwrap();
        assert_eq!(p.name, "StepClip");
        assert_eq!(p.authored_curves, 3);
        assert_eq!(p.authored_keys, 9);
        assert_eq!(p.times, vec![0., 0.5, 1.]);
        assert_eq!(p.nodes.len(), 1);
        let values = &p.nodes[0].samples;
        assert!((values[1].translation[0] - 0.02).abs() < 1e-8);
        assert!((values[2].translation[0] - 0.03).abs() < 1e-8);
    }
    #[test]
    fn original_writer_mixed_modes_refuse_and_all_linear_stays_on_existing_route() {
        use crate::{legacy_preset::LegacyExportPreset, legacy_writer::encode_editor_curve_modes};
        use mesh2motion_rust_fork_desktop_fbx::{
            export::{ExportBone, ExportClip, ExportScene, ExportTrack, ExportTrackTarget},
            TrackProperty,
        };
        let scene = || {
            const ID: [f64; 16] = [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ];
            ExportScene {
                bones: vec![ExportBone {
                    name: "StepBone".into(),
                    parent: None,
                    to_parent: ID,
                    to_world: ID,
                }],
                ancestors: vec![],
                meshes: vec![],
                materials: vec![],
                textures: vec![],
                pose_gaps: vec![],
                source_metadata: None,
                clips: vec![ExportClip {
                    name: "Mixed".into(),
                    duration_s: 1.,
                    tracks: vec![
                        ExportTrack {
                            target: ExportTrackTarget::Bone(0),
                            property: TrackProperty::Position,
                            times: vec![0., 1.],
                            values: vec![0., 0., 0., 1., 0., 0.],
                        },
                        ExportTrack {
                            target: ExportTrackTarget::Bone(0),
                            property: TrackProperty::Scale,
                            times: vec![0., 1.],
                            values: vec![1., 1., 1., 2., 2., 2.],
                        },
                    ],
                }],
            }
        };
        let bytes = encode_editor_curve_modes(
            scene(),
            LegacyExportPreset::Unity,
            Some(&[vec![true, false]]),
        )
        .unwrap();
        let d = editor_raw::acquire(&bytes).unwrap();
        assert!(matches!(
            plan_uniform_step(&d, 0),
            Err(TransferError::Unsupported(
                "mixed or non-previous STEP interpolation"
            ))
        ));
        let bytes = encode_editor_curve_modes(
            scene(),
            LegacyExportPreset::Unity,
            Some(&[vec![false, false]]),
        )
        .unwrap();
        let d = editor_raw::acquire(&bytes).unwrap();
        assert!(plan_uniform_step(&d, 0).unwrap().is_none());
    }
    #[test]
    fn actual_raw_constant_next_flag_is_not_silently_baked_as_linear() {
        let mut bytes = include_bytes!("../tests/fixtures/one-bone-native-step.fbx").to_vec();
        // Source array: compressed i32 [2] (constant-previous) becomes [258]
        // (constant-next); same twelve-byte stream and property extent.
        const PREVIOUS: [u8; 12] = [0x78, 0x9c, 0x63, 0x62, 0x60, 0x60, 0, 0, 0, 0x0c, 0, 3];
        const NEXT: [u8; 12] = [0x78, 0x9c, 0x63, 0x62, 0x64, 0x60, 0, 0, 0, 0x0f, 0, 4];
        let offsets = bytes
            .windows(b"KeyAttrFlags".len())
            .enumerate()
            .filter_map(|(i, w)| (w == b"KeyAttrFlags").then_some(i + 12 + 13))
            .collect::<Vec<_>>();
        assert_eq!(offsets.len(), 3);
        for offset in offsets {
            assert_eq!(bytes[offset..offset + 12], PREVIOUS);
            bytes[offset..offset + 12].copy_from_slice(&NEXT);
        }
        let d = editor_raw::acquire(&bytes).unwrap();
        assert!(d.scene.animation_curves().iter().all(|c| c
            .keys
            .iter()
            .all(|k| k.interpolation == Interpolation::ConstantNext)));
        assert!(matches!(
            plan_uniform_step(&d, 0),
            Err(TransferError::Unsupported(
                "constant-next STEP interpolation"
            ))
        ));
    }
    #[test]
    fn actual_owned_multijoint_step_source_holds_exact_raw_intervals() {
        use crate::ordinary_animation_source::owned_interchange_fixture as owned;
        let d = owned::assert_raw(owned::STEP, 6, Interpolation::ConstantPrevious);
        // plan_uniform_step itself compares every evaluated node against each
        // held-out interval midpoint before returning a plan.
        let p = plan_uniform_step(&d, 0).unwrap().unwrap();
        assert_eq!(p.authored_curves, owned::RAW_CURVES);
        assert_eq!(p.authored_keys, owned::RAW_KEYS);
        assert_eq!(p.nodes.len(), 66);
        assert_eq!(p.ticks.len(), 61);
        assert_eq!(p.ticks.first(), Some(&owned::START));
        assert_eq!(p.ticks.last(), Some(&owned::STOP));
        assert!((p.duration - 2.0).abs() < 1e-8);
        assert!(p.nodes.iter().all(|node| node.samples.len() == 61));
        assert!(
            p.nodes.iter().any(|node| {
                node.samples
                    .windows(2)
                    .any(|pair| !equivalent(pair[0], pair[1]))
            }),
            "authored motion not a vacuous stationary interval"
        );
    }
    #[test]
    fn classify_channel_modes_agreements_and_typed_refusals() {
        use fbx_rs::Interpolation::*;
        assert_eq!(
            classify_channel_modes(&[ConstantPrevious, ConstantPrevious]).unwrap(),
            ChannelMode::Step
        );
        assert_eq!(
            classify_channel_modes(&[Linear, Linear]).unwrap(),
            ChannelMode::Linear
        );
        assert!(matches!(
            classify_channel_modes(&[ConstantPrevious, Linear]),
            Err(TransferError::Unsupported(
                "mixed in-track interpolation not representable"
            ))
        ));
        assert!(matches!(
            classify_channel_modes(&[Linear, ConstantPrevious]),
            Err(TransferError::Unsupported(
                "mixed in-track interpolation not representable"
            ))
        ));
        assert!(matches!(
            classify_channel_modes(&[ConstantNext]),
            Err(TransferError::Unsupported(
                "constant-next interpolation not representable"
            ))
        ));
        assert!(matches!(
            classify_channel_modes(&[Cubic]),
            Err(TransferError::Unsupported(
                "cubic interpolation not representable"
            ))
        ));
        assert!(classify_channel_modes(&[]).is_err());
        // Axis tick agreement: identical (or single-present) axes pass;
        // divergence between present axes is a typed refusal.
        let same = vec![Some(vec![1, 2]), None, Some(vec![1, 2])];
        assert!(axis_agreement(&same).is_ok());
        let divergent = vec![Some(vec![1, 2]), Some(vec![1, 3]), None];
        assert!(matches!(
            axis_agreement(&divergent),
            Err(TransferError::Unsupported(
                "mixed channel axis tick divergence"
            ))
        ));
        assert!(axis_agreement(&[None, None, None]).is_ok());
    }
    fn mixed_modes_scene(
        position_times: Vec<f64>,
        position_values: Vec<f64>,
    ) -> mesh2motion_rust_fork_desktop_fbx::export::ExportScene {
        use mesh2motion_rust_fork_desktop_fbx::{
            export::{ExportBone, ExportClip, ExportScene, ExportTrack, ExportTrackTarget},
            TrackProperty,
        };
        const ID: [f64; 16] = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ];
        ExportScene {
            bones: vec![ExportBone {
                name: "StepBone".into(),
                parent: None,
                to_parent: ID,
                to_world: ID,
            }],
            ancestors: vec![],
            meshes: vec![],
            materials: vec![],
            textures: vec![],
            pose_gaps: vec![],
            source_metadata: None,
            clips: vec![ExportClip {
                name: "Mixed".into(),
                duration_s: 1.,
                tracks: vec![
                    ExportTrack {
                        target: ExportTrackTarget::Bone(0),
                        property: TrackProperty::Position,
                        times: position_times,
                        values: position_values,
                    },
                    ExportTrack {
                        target: ExportTrackTarget::Bone(0),
                        property: TrackProperty::Scale,
                        times: vec![0., 1.],
                        values: vec![1., 1., 1., 2., 2., 2.],
                    },
                ],
            }],
        }
    }
    #[test]
    fn real_source_mixed_step_linear_plan_is_per_property_exact() {
        use crate::{legacy_preset::LegacyExportPreset, legacy_writer::encode_editor_curve_modes};
        let bytes = encode_editor_curve_modes(
            mixed_modes_scene(
                vec![0., 0.5, 1.],
                vec![0., 0., 0., 0.02, 0., 0., 0.03, 0., 0.],
            ),
            LegacyExportPreset::Unity,
            Some(&[vec![true, false]]),
        )
        .unwrap();
        let d = editor_raw::acquire(&bytes).unwrap();
        // The uniform planner's contract is unchanged: it still refuses the
        // mixed stack with its exact existing typed error.
        assert!(matches!(
            plan_uniform_step(&d, 0),
            Err(TransferError::Unsupported(
                "mixed or non-previous STEP interpolation"
            ))
        ));
        let plan = plan_per_property(&d, 0).unwrap().unwrap();
        assert_eq!(plan.name, "Mixed");
        assert_eq!(plan.duration, 1.);
        assert_eq!(plan.channels.len(), 2);
        let translation = plan
            .channels
            .iter()
            .find(|c| c.property == b"Lcl Translation".to_vec())
            .unwrap();
        assert_eq!(translation.mode, ChannelMode::Step);
        assert_eq!(translation.times, vec![0., 0.5, 1.]);
        let tx = |i: usize| match translation.values[i] {
            PerPropertyKey::V3(v) => v[0],
            PerPropertyKey::V4(_) => panic!("translation channel must be width 3"),
        };
        // Value authority = the source's scene evaluation at every tick (the
        // uniform route's sample authority). fbx-rs scales animated positions
        // by unit_scale_factor * 0.01 on import (documented and unit-compared
        // against the app's FBXLoader in fbx-loader/src/export.rs:917-926);
        // the legacy-writer path does not restore file units, so authored raw
        // x=[0, 0.02, 0.03] evaluates to loader-space [0, 0.0002, 0.0003] —
        // numerical witness: 0.019999999552965164 * 0.01 =
        // 0.00019999999552965164.
        assert!(tx(0).abs() < 1e-8);
        assert!((tx(1) - 0.0002).abs() < 1e-8);
        assert!((tx(2) - 0.0003).abs() < 1e-8);
        let scaling = plan
            .channels
            .iter()
            .find(|c| c.property == b"Lcl Scaling".to_vec())
            .unwrap();
        assert_eq!(scaling.mode, ChannelMode::Linear);
        assert_eq!(scaling.times, vec![0., 1.]);
        let sx = |i: usize| match scaling.values[i] {
            PerPropertyKey::V3(v) => v[0],
            PerPropertyKey::V4(_) => panic!("scale channel must be width 3"),
        };
        assert!((sx(0) - 1.).abs() < 1e-8);
        assert!((sx(1) - 2.).abs() < 1e-8);
        assert_eq!(translation.node, scaling.node);
    }
    #[test]
    fn real_source_mixed_stack_edge_keys_carry_source_hold_values() {
        use crate::{legacy_preset::LegacyExportPreset, legacy_writer::encode_editor_curve_modes};
        // Keys authored INSIDE the take: the stack-edge keys must carry the
        // source's constant-hold values (evaluate authority), not resamples.
        let bytes = encode_editor_curve_modes(
            mixed_modes_scene(vec![0.25, 0.75], vec![0.02, 0., 0., 0.04, 0., 0.]),
            LegacyExportPreset::Unity,
            Some(&[vec![true, false]]),
        )
        .unwrap();
        let d = editor_raw::acquire(&bytes).unwrap();
        let plan = plan_per_property(&d, 0).unwrap().unwrap();
        let translation = plan
            .channels
            .iter()
            .find(|c| c.property == b"Lcl Translation".to_vec())
            .unwrap();
        assert_eq!(translation.mode, ChannelMode::Step);
        assert_eq!(translation.times, vec![0., 0.25, 0.75, 1.]);
        // Constant extrapolation: before the first authored key the source
        // holds the first value; after the last key it holds the last value.
        let tx = |i: usize| match translation.values[i] {
            PerPropertyKey::V3(v) => v[0],
            PerPropertyKey::V4(_) => panic!("translation channel must be width 3"),
        };
        // Constant hold in loader space: fbx-rs's import unit convention
        // (unit_scale_factor * 0.01, documented in fbx-loader/src/export.rs:
        // 917-926) applies to the held values too. Probe witness: raw hold
        // 0.02 evaluates to 0.00019999999552965164 at every pre-first-key
        // time; raw hold 0.04 to 0.0003999999910593033 after the last key;
        // the scale channel is unaffected (evaluate(0.1).scale = 1.1 exactly).
        eprintln!(
            "edge hold witness: tx = {} {} {} {}",
            tx(0),
            tx(1),
            tx(2),
            tx(3)
        );
        assert!((tx(0) - 0.0002).abs() < 1e-8);
        assert!((tx(1) - 0.0002).abs() < 1e-8);
        assert!((tx(2) - 0.0004).abs() < 1e-8);
        assert!((tx(3) - 0.0004).abs() < 1e-8);
    }
}
