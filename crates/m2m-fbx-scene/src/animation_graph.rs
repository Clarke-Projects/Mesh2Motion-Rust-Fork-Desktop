//! Exact known-fixture source animation graph and authored linear key evidence.
//! Constant-valued curves remain authored linear curves, never inferred STEP.
//! This is not a generic editor animation evaluator, bake, or activation.
use crate::node_graph::{
    project_acquired_graph, GraphError, GraphProjection, KnownGraphFixture, ModelKind,
};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, EdgeKind,
};
use std::collections::{BTreeMap, BTreeSet};

const TICKS_PER_SECOND: f64 = 46_186_158_000.0;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawStack {
    pub id: i64,
    pub record: usize,
    pub layer: i64,
    pub layer_record: usize,
    pub layer_edge: usize,
    /// Exact authored (record offset, tick value); both start fields absent.
    pub local_stop: (usize, i64),
    pub reference_stop: (usize, i64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawValue {
    pub id: i64,
    pub record: usize,
    pub layer_edge: usize,
    pub target: i64,
    pub target_edge: usize,
    pub property: &'static [u8],
    pub default_offsets: [usize; 3],
    pub default_bits: [u64; 3],
    pub curves: [i64; 3],
    pub curve_edges: [usize; 3],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawCurve {
    pub id: i64,
    pub record: usize,
    pub default: (usize, u64),
    /// KeyTime, KeyValueFloat, KeyAttrFlags, KeyAttrDataFloat, KeyAttrRefCount.
    pub offsets: [usize; 5],
    pub ticks: &'static [i64],
    pub value_bits: &'static [u32],
    pub flags: &'static [u32],
    pub attr_bits: &'static [u32],
    pub refs: &'static [u32],
}
include!("animation_fixture_data.rs");

#[derive(Debug, Clone, PartialEq)]
pub struct CurveWitness {
    pub raw: RawCurve,
    pub effective_index: usize,
    pub codec_keys: Vec<fbx_rs::Keyframe>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct TrackWitness {
    pub raw: RawValue,
    pub target_effective_index: usize,
    pub value_effective_index: usize,
    pub codec_default_bits: [u64; 3],
    /// Exact component order X/Y/Z.
    pub curves: Vec<CurveWitness>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct StackWitness {
    pub raw: RawStack,
    pub raw_stack_label: Vec<u8>,
    pub raw_layer_label: Vec<u8>,
    /// Source start fields genuinely absent; observed codec range is separate.
    pub authored_local_start: Option<(usize, i64)>,
    pub authored_reference_start: Option<(usize, i64)>,
    pub effective_stack_index: usize,
    pub effective_layer_index: usize,
    pub codec_time_begin: f64,
    pub codec_time_end: f64,
    /// Exact authored layer connection order, checked against codec values.
    pub tracks: Vec<TrackWitness>,
}
#[derive(Debug)]
pub struct AnimationProjection {
    graph: GraphProjection,
    stacks: Vec<StackWitness>,
}
impl AnimationProjection {
    pub fn graph(&self) -> &GraphProjection {
        &self.graph
    }
    pub fn stacks(&self) -> &[StackWitness] {
        &self.stacks
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn generic_animation_supported(&self) -> bool {
        false
    }
}
fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}

pub fn project_known_animation(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<AnimationProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    let graph = project_acquired_graph(fixture, bytes, &d)?;
    let stacks = project_animation(&graph, &d)?;
    Ok(AnimationProjection { graph, stacks })
}
fn project_animation(
    graph: &GraphProjection,
    d: &Diagnostic,
) -> Result<Vec<StackWitness>, GraphError> {
    let s = &d.scene;
    let animation_objects = d
        .evidence
        .objects
        .iter()
        .filter(|o| o.kind.starts_with(b"Animation"))
        .collect::<Vec<_>>();
    if graph.fixture() != KnownGraphFixture::Animated {
        if animation_objects.is_empty()
            && s.animation_stacks().is_empty()
            && s.animation_layers().is_empty()
            && s.animation_values().is_empty()
            && s.animation_curves().is_empty()
            && d.tracks.is_empty()
        {
            return Ok(vec![]);
        }
        return evidence("unexpected animation objects on exact static source");
    }
    let objects = animation_objects
        .iter()
        .map(|o| (o.id.0, *o))
        .collect::<BTreeMap<_, _>>();
    if objects.len() != 38
        || objects.len() != animation_objects.len()
        || s.animation_stacks().len() != 1
        || s.animation_layers().len() != 1
        || s.animation_values().len() != 9
        || s.animation_curves().len() != 27
        || d.tracks.len() != 9
    {
        return evidence("animation source/effective inventory differs");
    }
    let object = |id: i64, kind: &[u8], offset: usize| -> Result<&raw::Object, GraphError> {
        objects
            .get(&id)
            .copied()
            .filter(|o| o.kind == kind && o.record_offset == offset)
            .ok_or(GraphError::Evidence("exact animation object missing"))
    };
    let stack_object = object(RAW_STACK.id, b"AnimationStack", RAW_STACK.record)?;
    let layer_object = object(RAW_STACK.layer, b"AnimationLayer", RAW_STACK.layer_record)?;
    let stack = &s.animation_stacks()[0];
    let layer = &s.animation_layers()[0];
    if stack.source_id != RAW_STACK.id
        || layer.source_id != RAW_STACK.layer
        || stack.layers != [0]
        || stack.time_begin != 0.0
        || stack.time_end != RAW_STACK.local_stop.1 as f64 / TICKS_PER_SECOND
        || layer.values.len() != 9
        || layer.bindings.len() != 9
        || layer.weight_is_animated
    {
        return evidence("effective stack/layer identity or observed range differs");
    }
    let mut consumed = BTreeSet::new();
    let mut edge = |from: i64, to: i64, kind: EdgeKind, offset: usize| -> Result<(), GraphError> {
        if d.evidence
            .edges
            .iter()
            .filter(|e| {
                e.from.0 == from && e.to.0 == to && e.kind == kind && e.record_offset == offset
            })
            .count()
            != 1
            || !consumed.insert(offset)
        {
            return evidence("exact animation edge missing/duplicate");
        }
        Ok(())
    };
    edge(
        RAW_STACK.layer,
        RAW_STACK.id,
        EdgeKind::Object,
        RAW_STACK.layer_edge,
    )?;
    let mut tracks = Vec::new();
    let mut seen_values = BTreeSet::new();
    let mut seen_curves = BTreeSet::new();
    let mut seen_targets = BTreeSet::new();
    for (&vi, raw_value) in layer.values.iter().zip(RAW_VALUES) {
        object(raw_value.id, b"AnimationCurveNode", raw_value.record)?;
        let value = s
            .animation_values()
            .get(vi)
            .ok_or(GraphError::Evidence("effective animation value absent"))?;
        if value.source_id != raw_value.id
            || !seen_values.insert(vi)
            || value.default_value.map(f64::to_bits) != raw_value.default_bits
            || !seen_targets.insert((raw_value.target, raw_value.property))
        {
            return evidence("animation value identity/default/order differs");
        }
        edge(
            raw_value.id,
            RAW_STACK.layer,
            EdgeKind::Object,
            raw_value.layer_edge,
        )?;
        edge(
            raw_value.id,
            raw_value.target,
            EdgeKind::Property(raw_value.property.to_vec()),
            raw_value.target_edge,
        )?;
        let target = graph
            .nodes()
            .iter()
            .find(|n| {
                n.source.0 == raw_value.target
                    && matches!(n.kind, ModelKind::Limb | ModelKind::Null)
            })
            .ok_or(GraphError::Evidence(
                "animation target lacks exact limb/ancestor node",
            ))?;
        if layer
            .bindings
            .iter()
            .filter(|b| {
                b.value == vi && b.source_id == raw_value.target && b.property == raw_value.property
            })
            .count()
            != 1
            || d.tracks
                .iter()
                .filter(|t| {
                    t.layer.0 == RAW_STACK.layer
                        && t.target == target.source
                        && t.target_node == Some(target.effective_index)
                        && t.value.0 == raw_value.id
                        && t.property == raw_value.property
                })
                .count()
                != 1
        {
            return evidence("animation target/raw binding differs");
        }
        let mut curves = Vec::new();
        for (axis, name) in [b"d|X", b"d|Y", b"d|Z"].iter().enumerate() {
            let ci = value.curves[axis].ok_or(GraphError::Evidence("missing component curve"))?;
            let curve = s
                .animation_curves()
                .get(ci)
                .ok_or(GraphError::Evidence("missing effective component curve"))?;
            let raw_curve = RAW_CURVES
                .iter()
                .find(|c| c.id == raw_value.curves[axis])
                .ok_or(GraphError::Evidence("missing exact raw curve profile"))?;
            object(raw_curve.id, b"AnimationCurve", raw_curve.record)?;
            edge(
                raw_curve.id,
                raw_value.id,
                EdgeKind::Property(name.to_vec()),
                raw_value.curve_edges[axis],
            )?;
            if !seen_curves.insert(ci) {
                return evidence("ambiguous component curve identity");
            }
            qualify_curve(curve, raw_curve)?;
            curves.push(CurveWitness {
                raw: *raw_curve,
                effective_index: ci,
                codec_keys: curve.keys.clone(),
            });
        }
        tracks.push(TrackWitness {
            raw: *raw_value,
            target_effective_index: target.effective_index,
            value_effective_index: vi,
            codec_default_bits: value.default_value.map(f64::to_bits),
            curves,
        });
    }
    if seen_values.len() != 9
        || seen_curves.len() != 27
        || d.evidence.edges.iter().any(|e| {
            (objects.contains_key(&e.from.0) || objects.contains_key(&e.to.0))
                && !consumed.contains(&e.record_offset)
        })
    {
        return evidence("extra/unassociated animation inventory or edge");
    }
    Ok(vec![StackWitness {
        raw: RAW_STACK,
        raw_stack_label: stack_object.label.clone(),
        raw_layer_label: layer_object.label.clone(),
        authored_local_start: None,
        authored_reference_start: None,
        effective_stack_index: 0,
        effective_layer_index: 0,
        codec_time_begin: stack.time_begin,
        codec_time_end: stack.time_end,
        tracks,
    }])
}

fn qualify_curve(curve: &fbx_rs::AnimationCurve, raw: &RawCurve) -> Result<(), GraphError> {
    // Exact fixture flags contain explicit LINEAR (bit 4) and ancillary
    // tangent bits 0x6100. No other flag pattern or mixed mode is admitted.
    if curve.source_id != raw.id
        || raw.flags != [0x6104]
        || raw.refs != [raw.ticks.len() as u32]
        || raw.attr_bits.len() != 4
        || raw.ticks.len() != raw.value_bits.len()
        || curve.keys.len() != raw.ticks.len()
        || raw.ticks.windows(2).any(|p| p[0] >= p[1])
    {
        return evidence("curve key/flag/ref inventory differs or unqualified interpolation");
    }
    for (key, (&tick, &bits)) in curve.keys.iter().zip(raw.ticks.iter().zip(raw.value_bits)) {
        let value = f64::from(f32::from_bits(bits));
        if !value.is_finite()
            || key.ticks != tick
            || key.time.to_bits() != (tick as f64 / TICKS_PER_SECOND).to_bits()
            || key.value.to_bits() != value.to_bits()
            || key.interpolation != fbx_rs::Interpolation::Linear
        {
            return evidence("exact authored key tick/value/interpolation differs");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupted_effective_key_identity_or_interpolation_refuses() {
        let f = KnownGraphFixture::Animated;
        let d = raw::acquire(f.bytes()).unwrap();
        let raw = &RAW_CURVES[0];
        let curve = d
            .scene
            .animation_curves()
            .iter()
            .find(|c| c.source_id == raw.id)
            .unwrap();
        assert!(qualify_curve(curve, raw).is_ok());
        let mut changed = curve.clone();
        changed.keys[0].ticks += 1;
        assert!(qualify_curve(&changed, raw).is_err());
        let mut changed = curve.clone();
        changed.keys[0].value = 1.;
        assert!(qualify_curve(&changed, raw).is_err());
        let mut changed = curve.clone();
        changed.keys[0].interpolation = fbx_rs::Interpolation::ConstantPrevious;
        assert!(qualify_curve(&changed, raw).is_err());
        let mut changed = *raw;
        changed.flags = &[2];
        assert!(qualify_curve(curve, &changed).is_err());
    }
    #[test]
    fn raw_edge_duplicate_or_component_remapping_refuses() {
        let f = KnownGraphFixture::Animated;
        let mut d = raw::acquire(f.bytes()).unwrap();
        let g = project_acquired_graph(f, f.bytes(), &d).unwrap();
        let at = d
            .evidence
            .edges
            .iter()
            .position(|e| e.record_offset == RAW_VALUES[0].curve_edges[0])
            .unwrap();
        d.evidence.edges.push(d.evidence.edges[at].clone());
        assert!(project_animation(&g, &d).is_err());
        d.evidence.edges.pop();
        d.evidence.edges[at].kind = EdgeKind::Property(b"d|Z".to_vec());
        assert!(project_animation(&g, &d).is_err());
    }
}
