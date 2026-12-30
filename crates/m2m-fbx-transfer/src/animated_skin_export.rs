//! New ordinary skin animation writer scope with explicit ancestor targets.
//! Strict exact-linear Euler subset, separate from the legacy compatibility
//! conversion that intentionally reproduces source exporter interpolation.
use crate::{
    flat_export::{CanonicalFbxPreset, FlatExportError},
    skin_export::{plan_skin_export, plan_skin_export_internal},
};
use m2m_scene::{ChannelValue, Interpolation, Limits, Track, ValidatedScene};
use mesh2motion_rust_fork_desktop_fbx::{
    export::{
        self, ExportClip, ExportScene, ExportTrack, ExportTrackTarget, PreparedClipCurves,
        PreparedCurveRows,
    },
    TrackProperty,
};
fn refusal<T>(why: &'static str) -> Result<T, FlatExportError> {
    Err(FlatExportError::Unsupported(why))
}
fn vector_track<const N: usize>(
    target: ExportTrackTarget,
    property: TrackProperty,
    track: &Track<N>,
    duration: f64,
) -> Result<ExportTrack, FlatExportError> {
    if track.interpolation != Interpolation::Linear
        || track.keys.first().is_none_or(|k| k.time != 0.)
        || track
            .keys
            .last()
            .is_none_or(|k| (k.time - duration).abs() > 1e-10)
    {
        return refusal("unsupported interpolation or missing endpoint");
    }
    let mut times = Vec::with_capacity(track.keys.len());
    let mut values = Vec::with_capacity(track.keys.len() * N);
    for key in &track.keys {
        let ticks = export::seconds_to_ktime(key.time);
        if key.time * export::KTIME_PER_SECOND >= i64::MAX as f64
            || times
                .last()
                .is_some_and(|&prev| export::seconds_to_ktime(prev) >= ticks)
        {
            return refusal("FBX KTime collision or overflow");
        }
        if key.value.iter().any(|&v| !(v as f32).is_finite()) {
            return refusal("FBX float32 component overflow");
        }
        times.push(key.time);
        values.extend_from_slice(&key.value);
    }
    Ok(ExportTrack {
        target,
        property,
        times,
        values,
    })
}
fn rotation_track(
    target: ExportTrackTarget,
    track: &Track<4>,
    duration: f64,
) -> Result<ExportTrack, FlatExportError> {
    let out = vector_track(target, TrackProperty::Quaternion, track, duration)?;
    let euler = track
        .keys
        .iter()
        .map(|k| export::quaternion_to_euler_deg(k.value))
        .collect::<Vec<_>>();
    for (i, pair) in euler.windows(2).enumerate() {
        let a = pair[0];
        let b = pair[1];
        let delta = std::array::from_fn::<_, 3, _>(|k| (a[k] - b[k]).abs());
        if a.iter().chain(&b).any(|x| !x.is_finite())
            || delta.iter().any(|&d| d >= 180. - 1e-7)
            || delta.iter().filter(|&&d| d > 1e-7).count() > 1
        {
            return refusal("quaternion path is not a qualified single Euler axis");
        }
        if delta.iter().any(|&d| d > 1e-7) && (a[1].abs() >= 89.99999 || b[1].abs() >= 89.99999) {
            return refusal("rotation approaches Euler singularity");
        }
        for key in [&track.keys[i], &track.keys[i + 1]] {
            if (key.value.iter().map(|v| v * v).sum::<f64>() - 1.).abs() > 1e-5 {
                return refusal("nonunit rotation key");
            }
        }
    }
    Ok(out)
}
/// STEP keys are exact constant-previous values, so quaternion paths need
/// no Euler interpolation between keys. Conversion uses the same order-0
/// codec; refuse singular/invalid keys rather than silently changing pose.
fn step_track<const N: usize>(
    target: ExportTrackTarget,
    property: TrackProperty,
    track: &Track<N>,
    duration: f64,
) -> Result<ExportTrack, FlatExportError> {
    let mut keys = track.clone();
    // The existing vector gate validates endpoints, extent, finite values
    // and integer FBX tick collisions; the explicit curve flag is below.
    keys.interpolation = Interpolation::Linear;
    let out = vector_track(target, property, &keys, duration)?;
    if property == TrackProperty::Quaternion {
        for key in &keys.keys {
            let q: [f64; 4] = key
                .value
                .as_slice()
                .try_into()
                .map_err(|_| FlatExportError::Unsupported("rotation width"))?;
            if (q.iter().map(|v| v * v).sum::<f64>() - 1.).abs() > 1e-5 {
                return refusal("nonunit rotation key");
            }
            let e = export::quaternion_to_euler_deg(q);
            if e.iter().any(|v| !v.is_finite()) || e[1].abs() >= 89.99999 {
                return refusal("STEP rotation approaches Euler singularity");
            }
            if !quantized_euler_matches(e, q) {
                return refusal("STEP rotation exceeds Float32 FBX precision");
            }
        }
    }
    Ok(out)
}

/// Independent order-0 recomposition after the actual FBX f32 curve
/// component narrowing. Quaternion signs do not change orientation.
fn quantized_euler_matches(e: [f64; 3], q: [f64; 4]) -> bool {
    let [x, y, z] = e.map(|a| f64::from(a as f32).to_radians() * 0.5);
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    let got = [
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    ];
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if (norm - 1.).abs() > 1e-5 || !norm.is_finite() {
        return false;
    }
    let dot = got
        .iter()
        .zip(q)
        .map(|(a, b)| a * b / norm)
        .sum::<f64>()
        .abs();
    2. * dot.clamp(0., 1.).acos() <= 2e-6
}

/// Exact continuous Euler branch for an FBX linear track whose quaternion
/// interval is a single fixed Euler-axis arc, including crossing ±180°.
/// A different Euler representation of the same key is acceptable; a
/// multi-axis segment, ambiguous half-turn or unqualified singular key is
/// not. Constant axes are held exactly, not numerically resampled.
fn continuous_single_axis(track: &Track<4>) -> Result<Vec<[f64; 3]>, FlatExportError> {
    let mut result = Vec::with_capacity(track.keys.len());
    for key in &track.keys {
        let q = key.value;
        let base = export::quaternion_to_euler_deg(q);
        if base[1].abs() >= 89.99999 || !quantized_euler_matches(base, q) {
            return refusal("rotation approaches Euler singularity or Float32 precision limit");
        }
        let Some(&prev) = result.last() else {
            result.push(base);
            continue;
        };
        // Same Rz*Ry*Rx matrix under both standard equivalent branches.
        let alternate = [base[0] + 180., 180. - base[1], base[2] + 180.];
        let mut candidates = Vec::new();
        for seed in [base, alternate] {
            let mut candidate =
                std::array::from_fn(|i| seed[i] + ((prev[i] - seed[i]) / 360.).round() * 360.);
            for i in 0..3 {
                if (candidate[i] - prev[i]).abs() <= 1e-7 {
                    candidate[i] = prev[i];
                }
            }
            let delta = std::array::from_fn::<_, 3, _>(|i| (candidate[i] - prev[i]).abs());
            if delta.iter().any(|d| *d >= 180. - 1e-7)
                || delta.iter().filter(|d| **d > 0.).count() > 1
                || !quantized_euler_matches(candidate, q)
            {
                continue;
            }
            // Unique exact one-axis angular path. Equivalent candidates
            // with identical component rows do not create an ambiguity.
            if !candidates.iter().any(|row: &[f64; 3]| {
                row.iter()
                    .zip(candidate)
                    .all(|(a, b)| (a - b).abs() <= 1e-7)
            }) {
                candidates.push(candidate);
            }
        }
        let [one] = candidates.as_slice() else {
            return refusal("quaternion path is not a qualified continuous single Euler axis");
        };
        result.push(*one);
    }
    Ok(result)
}

pub fn plan_animated_skin_export(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<ExportScene, FlatExportError> {
    let rest = rest_snapshot(scene)?;
    let mut out = plan_skin_export(&rest, preset)?;
    append_qualified_animation(scene, &mut out)?;
    Ok(out)
}

fn rest_snapshot(scene: &ValidatedScene) -> Result<ValidatedScene, FlatExportError> {
    if scene.scene().clips.is_empty() {
        return refusal("missing animation");
    }
    let mut rest = scene.scene().clone();
    rest.clips.clear();
    rest.validate(&Limits::default())
        .map_err(|_| FlatExportError::Unsupported("invalid rest snapshot"))
}

/// Explicit new animation on the canonical rest snapshot, with default
/// material only. No source material/texture replay, associate model,
/// unsupported interpolation or ordinary fallback.
pub fn encode_nonordinary_animated_skin_default_material(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    let rest = rest_snapshot(scene)?;
    let (mut out, rows) = plan_skin_export_internal(&rest, preset, true)?;
    let prepared = append_prepared_animation(scene, &mut out)?;
    match prepared {
        Some(curves) => export::export_with_nonordinary_skin_animation_curves(&out, &rows, &curves),
        None => export::export_with_nonordinary_skin_animation(&out, &rows),
    }
    .map_err(FlatExportError::Codec)
}

pub(crate) fn append_qualified_animation(
    scene: &ValidatedScene,
    out: &mut ExportScene,
) -> Result<(), FlatExportError> {
    append_animation_impl(scene, out, false).map(|_| ())
}

/// Use the existing prepared FBX curve codec only when the exact source
/// contains STEP channels or an exact continuous single-axis Euler branch.
/// Existing strict all-linear emission remains byte-for-byte unchanged;
/// mixed channels use explicit per-property flags.
pub(crate) fn append_prepared_animation(
    scene: &ValidatedScene,
    out: &mut ExportScene,
) -> Result<Option<Vec<PreparedClipCurves>>, FlatExportError> {
    append_animation_impl(scene, out, true)
}

fn append_animation_impl(
    scene: &ValidatedScene,
    out: &mut ExportScene,
    allow_step: bool,
) -> Result<Option<Vec<PreparedClipCurves>>, FlatExportError> {
    let src = scene.scene();
    let mut budget = 0usize;
    let mut any_prepared = false;
    let mut prepared = Vec::new();
    for clip in &src.clips {
        if clip.channels.is_empty()
            || clip.duration <= 0.
            || clip.duration * export::KTIME_PER_SECOND >= i64::MAX as f64
        {
            return refusal("unrepresentable clip extent");
        }
        let mut tracks = Vec::with_capacity(clip.channels.len());
        let mut curve_tracks = Vec::with_capacity(clip.channels.len());
        for ch in &clip.channels {
            let name = &src.nodes[ch.node.index()].name;
            let target = if let Some(i) = out.bones.iter().position(|b| &b.name == name) {
                ExportTrackTarget::Bone(i)
            } else if let Some(i) = out.ancestors.iter().position(|n| &n.name == name) {
                ExportTrackTarget::Ancestor(i)
            } else {
                return refusal("unsupported animation target");
            };
            let (t, step, continuous) = match &ch.values {
                ChannelValue::Translation(t)
                    if allow_step && t.interpolation == Interpolation::Step =>
                {
                    (
                        step_track(target, TrackProperty::Position, t, clip.duration)?,
                        true,
                        None,
                    )
                }
                ChannelValue::Scale(t) if allow_step && t.interpolation == Interpolation::Step => (
                    step_track(target, TrackProperty::Scale, t, clip.duration)?,
                    true,
                    None,
                ),
                ChannelValue::Rotation(t)
                    if allow_step && t.interpolation == Interpolation::Step =>
                {
                    (
                        step_track(target, TrackProperty::Quaternion, t, clip.duration)?,
                        true,
                        None,
                    )
                }
                ChannelValue::Translation(t) => (
                    vector_track(target, TrackProperty::Position, t, clip.duration)?,
                    false,
                    None,
                ),
                ChannelValue::Scale(t) => (
                    vector_track(target, TrackProperty::Scale, t, clip.duration)?,
                    false,
                    None,
                ),
                ChannelValue::Rotation(t) => {
                    // Prefer the existing strict representation whenever it
                    // qualifies, preserving byte-for-byte ordinary output.
                    match rotation_track(target, t, clip.duration) {
                        Ok(track) => (track, false, None),
                        Err(_) if allow_step && t.interpolation == Interpolation::Linear => {
                            let track =
                                vector_track(target, TrackProperty::Quaternion, t, clip.duration)?;
                            let euler = continuous_single_axis(t)?;
                            (track, false, Some(euler))
                        }
                        Err(e) => return Err(e),
                    }
                }
                ChannelValue::MorphWeights(_) => return refusal("unsupported morph animation"),
            };
            budget = budget
                .checked_add(t.times.len())
                .filter(|b| *b <= 250_000)
                .ok_or(FlatExportError::ResourceLimit)?;
            any_prepared |= step || continuous.is_some();
            if allow_step {
                let mut axes: [Vec<f32>; 3] =
                    std::array::from_fn(|_| Vec::with_capacity(t.times.len()));
                for (i, value) in t.values.chunks_exact(t.property.dim()).enumerate() {
                    let v: [f64; 3] = if let Some(rows) = &continuous {
                        rows[i]
                    } else if t.property == TrackProperty::Quaternion {
                        export::quaternion_to_euler_deg(
                            value
                                .try_into()
                                .map_err(|_| FlatExportError::Unsupported("rotation width"))?,
                        )
                    } else {
                        value
                            .try_into()
                            .map_err(|_| FlatExportError::Unsupported("vector width"))?
                    };
                    for (axis, component) in axes.iter_mut().zip(v) {
                        axis.push(component as f32);
                    }
                }
                curve_tracks.push(PreparedCurveRows {
                    ticks: t
                        .times
                        .iter()
                        .map(|&time| export::seconds_to_ktime(time))
                        .collect(),
                    axes,
                    step,
                });
            }
            tracks.push(t);
        }
        if allow_step {
            prepared.push(PreparedClipCurves {
                stop: export::seconds_to_ktime(clip.duration),
                tracks: curve_tracks,
            });
        }
        out.clips.push(ExportClip {
            name: clip.name.clone(),
            duration_s: clip.duration,
            tracks,
        });
    }
    Ok(any_prepared.then_some(prepared))
}
pub fn encode_animated_skin_export(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    let rest = rest_snapshot(scene)?;
    let mut out = plan_skin_export(&rest, preset)?;
    match append_prepared_animation(scene, &mut out)? {
        Some(curves) => export::export_with_prepared_curves(&out, &curves),
        None => export::export(&out),
    }
    .map_err(FlatExportError::Codec)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::known_animation_scene::decode_known_animated_scene;
    use m2m_fbx_scene::node_graph::KnownGraphFixture;
    const PRESET: CanonicalFbxPreset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
    #[test]
    fn actual_animated_source_including_ancestor_and_child() {
        let source = decode_known_animated_scene(KnownGraphFixture::Animated.bytes()).unwrap();
        let plan = plan_animated_skin_export(&source, PRESET).unwrap();
        assert_eq!(plan.clips.len(), 1);
        assert!(plan.clips[0]
            .tracks
            .iter()
            .any(|t| matches!(t.target, ExportTrackTarget::Ancestor(_))));
        assert!(plan.clips[0].tracks.iter().any(|t| matches!(
            t.target,
            ExportTrackTarget::Bone(_)
        ) && t.property == TrackProperty::Quaternion
            && t.times.len() > 2));
        let out = encode_animated_skin_export(&source, PRESET).unwrap();
        if let Some(p) = std::env::var_os("M2M_FBX_ANIMATED_EXPORT_RECEIPT") {
            std::fs::write(p, out).unwrap();
        }
    }
    #[test]
    fn actual_nonordinary_modes_with_source_derived_new_animation() {
        use m2m_scene::{AnimationClip, Channel, ClipProvenance, NodeId};
        let animation = decode_known_animated_scene(KnownGraphFixture::Animated.bytes()).unwrap();
        let authored = &animation.scene().clips[0];
        let reference = authored
            .channels
            .iter()
            .find_map(|ch| match &ch.values {
                ChannelValue::Rotation(t)
                    if animation.scene().nodes[ch.node.index()].name == "Child" =>
                {
                    Some(t)
                }
                _ => None,
            })
            .unwrap();
        // New edited linear motion using the two exact endpoints of an
        // independently authored source clip. Do not claim original
        // intermediate source samples survive this explicit edit.
        let mut track = reference.clone();
        track.keys = vec![
            reference.keys.first().unwrap().clone(),
            reference.keys.last().unwrap().clone(),
        ];
        for (index, bytes) in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ]
        .into_iter()
        .enumerate()
        {
            let decode = crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
            let (source, v) = decode(bytes).unwrap();
            let mut s = v.scene().clone();
            assert!(s.clips.is_empty());
            let child = s.nodes.iter().position(|n| n.name == "Child").unwrap();
            s.clips.push(AnimationClip {
                name: "Edited source endpoints".into(),
                duration: authored.duration,
                provenance: ClipProvenance::Authored,
                channels: vec![Channel {
                    node: NodeId::new(child as u32),
                    values: ChannelValue::Rotation(track.clone()),
                }],
            });
            let v = s.clone().validate(&Limits::default()).unwrap();
            let encoded = encode_nonordinary_animated_skin_default_material(&v, PRESET).unwrap();
            let (reloaded, rv) = decode(&encoded).unwrap();
            assert_eq!(source.schema_version, reloaded.schema_version);
            assert_eq!(source.bindings.len(), reloaded.bindings.len());
            for (a, b) in source.bindings.iter().zip(&reloaded.bindings) {
                assert_eq!(a.deformation, b.deformation);
                for (p, q) in a.primitives.iter().zip(&b.primitives) {
                    assert_eq!(p.skin_indices, q.skin_indices);
                    assert_eq!(p.skin_weights, q.skin_weights);
                    assert_eq!(p.dq_weights, q.dq_weights);
                }
            }
            let [clip] = rv.scene().clips.as_slice() else {
                panic!("expected one take")
            };
            assert_eq!(clip.name, "Edited source endpoints");
            assert!((clip.duration - authored.duration).abs() <= 1e-8);
            let actual = clip
                .channels
                .iter()
                .find_map(|ch| match &ch.values {
                    ChannelValue::Rotation(t)
                        if rv.scene().nodes[ch.node.index()].name == "Child" =>
                    {
                        Some(t)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(actual.keys.len() >= 2);
            let angle = |q: [f64; 4]| 2. * q[2].atan2(q[3]);
            let begin = angle(track.keys[0].value);
            let end = angle(track.keys[1].value);
            for k in &actual.keys {
                let expected = begin + (end - begin) * k.time / clip.duration;
                let measured = angle(k.value);
                let error = (measured - expected)
                    .sin()
                    .atan2((measured - expected).cos())
                    .abs();
                assert!(
                    error < 2e-6,
                    "rotation at {}: {measured} vs {expected}",
                    k.time
                );
                assert!(k.value[0].abs() < 1e-6 && k.value[1].abs() < 1e-6);
            }
            assert!(encode_animated_skin_export(&v, PRESET).is_err());
            let ChannelValue::Rotation(t) = &mut s.clips[0].channels[0].values else {
                panic!()
            };
            t.interpolation = Interpolation::Step;
            let stepped = encode_nonordinary_animated_skin_default_material(
                &s.validate(&Limits::default()).unwrap(),
                PRESET,
            )
            .unwrap();
            let (_, stepped_scene) = decode(&stepped).unwrap();
            let t = stepped_scene.scene().clips[0]
                .channels
                .iter()
                .find_map(|ch| match &ch.values {
                    ChannelValue::Rotation(t)
                        if stepped_scene.scene().nodes[ch.node.index()].name == "Child" =>
                    {
                        Some(t)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(t.interpolation, Interpolation::Step);
            assert_eq!(t.keys.len(), 2);
            for (key, original) in t.keys.iter().zip(&track.keys) {
                assert!((key.time - original.time).abs() < 1e-8);
                let d = key
                    .value
                    .iter()
                    .zip(original.value)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    .abs();
                assert!((1. - d).abs() < 1e-10);
            }
            if let Some(dir) = std::env::var_os("M2M_FBX_NONORDINARY_ANIMATED_WRITER_RECEIPTS") {
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("nonordinary-animated-{index}.fbx")),
                    encoded,
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn refuses_discrete_and_multiaxis_quaternion() {
        let source = decode_known_animated_scene(KnownGraphFixture::Animated.bytes()).unwrap();
        let mut s = source.scene().clone();
        let ChannelValue::Translation(ref mut t) = s.clips[0].channels[0].values else {
            panic!()
        };
        t.interpolation = Interpolation::Step;
        assert!(
            plan_animated_skin_export(&s.validate(&Limits::default()).unwrap(), PRESET).is_err()
        );
        let mut s = source.scene().clone();
        for ch in &mut s.clips[0].channels {
            if let ChannelValue::Rotation(t) = &mut ch.values {
                if t.keys.len() > 2 {
                    t.keys[1].value = [0.5, 0.5, 0., std::f64::consts::FRAC_1_SQRT_2];
                }
            }
        }
        assert!(
            plan_animated_skin_export(&s.validate(&Limits::default()).unwrap(), PRESET).is_err()
        );
    }
}
