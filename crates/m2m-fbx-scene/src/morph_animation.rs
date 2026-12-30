// Source-only projection of an independently-authored shape weight take.
// One full shape per channel, no layered weights or mixed interpolation.
use fbx_rs::{ExtrapolationMode, Interpolation as SourceInterpolation};
use m2m_scene::{Interpolation, MorphKey, MorphTrack};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{Diagnostic, EdgeKind, SourceId};
use std::collections::{BTreeMap, BTreeSet};

pub fn project_morph_track(
    d: &Diagnostic,
    mesh_index: usize,
    stack_index: usize,
) -> Result<Option<MorphTrack>, &'static str> {
    crate::morph_projection::verify_morph_inventory(d)
        .map_err(|_| "unqualified morph resource graph")?;
    let s = &d.scene;
    let mesh = s.meshes().get(mesh_index).ok_or("unknown morph mesh")?;
    let stack = s
        .animation_stacks()
        .get(stack_index)
        .ok_or("unknown morph take")?;
    let mut channels = Vec::new();
    for &di in mesh.blend_deformers() {
        for &ci in &s
            .blend_deformers()
            .get(di)
            .ok_or("unknown morph deformer")?
            .channels
        {
            let channel = s.blend_channels().get(ci).ok_or("unknown morph channel")?;
            let [key] = channel.keyframes.as_slice() else {
                return Err("in-between morph animation");
            };
            if key.target_weight != 1.
                || channel.target_shape != Some(key.shape)
                || !(0. ..=1.).contains(&channel.weight)
            {
                return Err("unsupported morph weight domain");
            }
            channels.push((
                channel.source_id.ok_or("missing morph channel source ID")?,
                channel.weight,
            ));
        }
    }
    let ids = channels.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>();
    if ids.len() != channels.len() {
        return Err("duplicate morph channel source ID");
    }
    let layers = stack
        .layers
        .iter()
        .map(|&i| s.animation_layers().get(i).ok_or("unknown animation layer"))
        .collect::<Result<Vec<_>, _>>()?;
    if !layers.iter().any(|l| {
        l.bindings
            .iter()
            .any(|b| b.property == b"DeformPercent" && ids.contains(&b.source_id))
    }) {
        return Ok(None);
    }
    let [layer] = layers.as_slice() else {
        return Err("multiple animated morph layers");
    };
    if layer.weight_is_animated || layer.weight != 1. {
        return Err("non-unit or animated morph layer weight");
    }
    const TICKS: f64 = 46_186_158_000.;
    fn tick(t: f64) -> Result<i64, &'static str> {
        let v = t * TICKS;
        if !v.is_finite() || v.abs() >= ((1_u64 << 53) as f64) || (v - v.round()).abs() > 0.25 {
            return Err("morph time outside exact tick domain");
        }
        Ok(v.round() as i64)
    }
    let begin = tick(stack.time_begin)?;
    let end = tick(stack.time_end)?;
    if begin >= end {
        return Err("invalid morph take range");
    }
    let mut times = BTreeSet::from([begin, end]);
    let mut curves = BTreeMap::new();
    let mut curve_ids = BTreeSet::new();
    let mut varying = None;
    for b in &layer.bindings {
        if b.property != b"DeformPercent" {
            continue;
        }
        if !ids.contains(&b.source_id) {
            return Err("morph target is not the selected mesh");
        }
        let value = s
            .animation_values()
            .get(b.value)
            .ok_or("unknown morph curve node")?;
        let source = SourceId(value.source_id);
        let target = SourceId(b.source_id);
        if d.tracks
            .iter()
            .filter(|t| {
                t.layer == SourceId(layer.source_id)
                    && t.target == target
                    && t.target_node.is_none()
                    && t.value == source
                    && t.property == b"DeformPercent"
            })
            .count()
            != 1
        {
            return Err("morph property source edge mismatch");
        }
        let [Some(curve_index), None, None] = value.curves else {
            return Err("non-scalar morph curve");
        };
        let curve = s
            .animation_curves()
            .get(curve_index)
            .ok_or("unknown morph curve")?;
        let curve_id = SourceId(curve.source_id);
        if !curve_ids.insert(curve_id)||d.evidence.objects.iter().filter(|o|o.id==curve_id&&o.kind==b"AnimationCurve").count()!=1
            ||d.evidence.edges.iter().filter(|e|e.from==curve_id&&e.to==source&&matches!(&e.kind,EdgeKind::Property(p) if p==b"d|DeformPercent"||p==b"DeformPercent")).count()!=1
            || d.evidence.edges.iter().filter(|e|e.to==source&&d.evidence.objects.iter().any(|o|o.id==e.from&&o.kind==b"AnimationCurve")).count()!=1 {return Err("morph scalar source curve edge mismatch")}
        if curve.pre_extrapolation.mode != ExtrapolationMode::Constant
            || curve.post_extrapolation.mode != ExtrapolationMode::Constant
        {
            return Err("nonconstant morph extrapolation");
        }
        if curve.keys.is_empty() || curve.keys.windows(2).any(|p| p[0].ticks >= p[1].ticks) {
            return Err("invalid morph curve times");
        }
        for k in &curve.keys {
            if tick(k.time)? != k.ticks || !(0. ..=100.).contains(&k.value) {
                return Err("invalid morph curve time or weight");
            }
            if k.ticks > begin && k.ticks < end {
                times.insert(k.ticks);
            }
        }
        for pair in curve.keys.windows(2) {
            if pair[0].value == pair[1].value && pair[0].interpolation != SourceInterpolation::Cubic
            {
                continue;
            }
            let i = match pair[0].interpolation {
                SourceInterpolation::Linear => Interpolation::Linear,
                SourceInterpolation::ConstantPrevious => Interpolation::Step,
                _ => return Err("cubic or constant-next morph interpolation"),
            };
            if varying.is_some_and(|p| p != i) {
                return Err("mixed morph slot interpolation");
            }
            varying = Some(i);
        }
        if curves
            .insert(b.source_id, (curve, value.default_value[0]))
            .is_some()
        {
            return Err("duplicate morph property binding");
        }
    }
    if times
        .len()
        .checked_mul(channels.len())
        .is_none_or(|n| n > 250_000)
    {
        return Err("morph key budget");
    }
    let interpolation = varying.unwrap_or(Interpolation::Linear);
    let sample = |time: f64| -> Result<Vec<f64>, &'static str> {
        channels
            .iter()
            .map(|(id, default)| {
                let expected = if let Some((curve, fallback)) = curves.get(id) {
                    curve
                        .evaluate(time, *fallback)
                        .map_err(|_| "morph curve evaluation")?
                        * 0.01
                } else {
                    *default
                };
                let actual = s
                    .evaluate_property(Some(stack_index), *id, b"DeformPercent", time)
                    .map_err(|_| "morph property evaluation")?
                    .components[0]
                    * 0.01;
                if !(0. ..=1.).contains(&actual) || (actual - expected).abs() > 1e-10 {
                    return Err("morph layer evaluation differs from exact scalar source");
                }
                Ok(actual)
            })
            .collect()
    };
    let mut keys = Vec::with_capacity(times.len());
    for &time in &times {
        keys.push(MorphKey {
            time: (time - begin) as f64 / TICKS,
            weights: sample(time as f64 / TICKS)?,
            in_tangent: None,
            out_tangent: None,
        });
    }
    for (a, b) in keys.iter().zip(keys.iter().skip(1)) {
        for f in [0.25, 0.5, 0.75] {
            let actual = sample(begin as f64 / TICKS + a.time + (b.time - a.time) * f)?;
            for ((x, y), z) in a.weights.iter().zip(&b.weights).zip(actual) {
                let v = if interpolation == Interpolation::Step {
                    *x
                } else {
                    x + (y - x) * f
                };
                if (v - z).abs() > 1e-8 {
                    return Err("morph interval differs from canonical interpolation");
                }
            }
        }
    }
    Ok(Some(MorphTrack {
        interpolation,
        keys,
    }))
}

/// Blender writes duplicate animated custom Geometry properties bearing the
/// actual BlendShapeChannel names. Admit only exact redundant scalar source
/// curves with unique source mesh/slot association, not arbitrary properties.
pub fn redundant_geometry_morph_bindings(
    d: &Diagnostic,
    mesh_index: usize,
    stack_index: usize,
) -> Result<BTreeSet<(i64, Vec<u8>)>, &'static str> {
    let s = &d.scene;
    let mesh = s
        .meshes()
        .get(mesh_index)
        .ok_or("animated morph mesh identity")?;
    let mesh_id = mesh.source_id().ok_or("animated morph raw mesh identity")?;
    let stack = s
        .animation_stacks()
        .get(stack_index)
        .ok_or("animated morph stack identity")?;
    let layers = stack
        .layers
        .iter()
        .map(|&i| {
            s.animation_layers()
                .get(i)
                .ok_or("animated morph layer identity")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = BTreeSet::new();
    for layer in layers {
        let bindings = &layer.bindings;
        for alias in bindings
            .iter()
            .filter(|b| b.source_id == mesh_id && b.property != b"DeformPercent")
        {
            let matches = mesh
                .blend_deformers()
                .iter()
                .flat_map(|&di| s.blend_deformers()[di].channels.iter())
                .map(|&ci| &s.blend_channels()[ci])
                .filter(|c| c.name.as_bytes() == alias.property)
                .collect::<Vec<_>>();
            let [channel] = matches.as_slice() else {
                return Err("unrepresented animated Geometry property");
            };
            let channel_id = channel.source_id.ok_or("animated morph channel identity")?;
            let actual = bindings
                .iter()
                .filter(|b| b.source_id == channel_id && b.property == b"DeformPercent")
                .collect::<Vec<_>>();
            let [actual] = actual.as_slice() else {
                return Err("missing unique scalar shape target for Geometry alias");
            };
            if !d
                .evidence
                .objects
                .iter()
                .any(|o| o.id == SourceId(mesh_id) && o.kind == b"Geometry" && o.subtype == b"Mesh")
            {
                return Err("raw animated Geometry identity");
            }
            let av = s
                .animation_values()
                .get(alias.value)
                .ok_or("missing Geometry alias curve node")?;
            let cv = s
                .animation_values()
                .get(actual.value)
                .ok_or("missing actual shape curve node")?;
            let [Some(ai), None, None] = av.curves else {
                return Err("non-scalar Geometry alias");
            };
            let [Some(ci), None, None] = cv.curves else {
                return Err("non-scalar shape curve");
            };
            let a = s
                .animation_curves()
                .get(ai)
                .ok_or("missing Geometry alias curve")?;
            let c = s
                .animation_curves()
                .get(ci)
                .ok_or("missing actual shape curve")?;
            // The raw editor audit does not retain arbitrary Geometry
            // Properties70 defaults. Require the exact identical curve to
            // cover the entire take; no unauthenticated property default is
            // needed at any time. The actual shape channel still owns the
            // separately authenticated static default.
            if a.keys.first().is_none_or(|k| k.time > stack.time_begin)
                || a.keys.last().is_none_or(|k| k.time < stack.time_end)
            {
                return Err("Geometry alias curve does not cover complete take");
            }
            for k in &a.keys {
                let av = s
                    .evaluate_property(Some(stack_index), mesh_id, &alias.property, k.time)
                    .map_err(|_| "Geometry alias evaluation")?
                    .components[0];
                let cv = s
                    .evaluate_property(Some(stack_index), channel_id, b"DeformPercent", k.time)
                    .map_err(|_| "shape target evaluation")?
                    .components[0];
                if (av - cv).abs() > 1e-10 {
                    return Err("Geometry alias evaluated value differs");
                }
            }
            let property = [b"d|".as_slice(), alias.property.as_slice()].concat();
            if av.source_id == cv.source_id
                || a.source_id == c.source_id
                || av.default_value != cv.default_value
                || a.keys != c.keys
                || a.pre_extrapolation != c.pre_extrapolation
                || a.post_extrapolation != c.post_extrapolation
                || d.tracks
                    .iter()
                    .filter(|t| {
                        t.layer == SourceId(layer.source_id)
                            && t.target == SourceId(mesh_id)
                            && t.value == SourceId(av.source_id)
                            && t.property == alias.property
                            && t.target_node.is_none()
                    })
                    .count()
                    != 1
                || d.evidence
                    .edges
                    .iter()
                    .filter(|e| {
                        e.from == SourceId(a.source_id)
                            && e.to == SourceId(av.source_id)
                            && matches!(&e.kind,EdgeKind::Property(p) if p==&property)
                    })
                    .count()
                    != 1
                || !out.insert((mesh_id, alias.property.clone()))
            {
                return Err("animated Geometry alias differs from actual shape curve");
            }
        }
    }
    Ok(out)
}
