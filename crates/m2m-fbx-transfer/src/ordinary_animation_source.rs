//! Ordinary animation source transfer: source-only skeleton with real bones,
//! no dummy mesh, synthetic inverse binds or second FBX decoder. The shared
//! node and clip functions retain the verified generic skin route's numeric
//! construction, and add exact uniform STEP source proof. The actual editor
//! cutover is separate so target mesh admission remains strict.
use crate::{
    project_geometry,
    skin_scene_transfer::{trs, Trs},
    step_animation_source::{ChannelMode, PerPropertyKey},
    TransferError,
};
use m2m_scene::*;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{self as raw, Scalar};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
type Result<T> = std::result::Result<T, TransferError>;
fn bad<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Invalid(s))
}
fn refuse<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(s))
}
pub(crate) fn id(i: usize) -> Result<NodeId> {
    i.checked_sub(1)
        .and_then(|i| u32::try_from(i).ok())
        .map(NodeId::new)
        .ok_or(TransferError::Invalid("source node index"))
}
fn source_axis(d: &raw::Diagnostic, component: &[u8], sign: &[u8]) -> Result<Axis> {
    let property = |n: &[u8]| {
        d.evidence
            .settings
            .iter()
            .find(|p| p.name == n)
            .and_then(|p| p.values.first())
            .and_then(|v| match v {
                Scalar::I32(x) => Some(i64::from(*x)),
                Scalar::I64(x) => Some(*x),
                _ => None,
            })
    };
    match (property(component), property(sign)) {
        (Some(0), Some(1)) => Ok(Axis::PosX),
        (Some(0), Some(-1)) => Ok(Axis::NegX),
        (Some(1), Some(1)) => Ok(Axis::PosY),
        (Some(1), Some(-1)) => Ok(Axis::NegY),
        (Some(2), Some(1)) => Ok(Axis::PosZ),
        (Some(2), Some(-1)) => Ok(Axis::NegZ),
        _ => bad("source axes"),
    }
}
fn name(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            if "[].:/".contains(c) {
                None
            } else if c.is_whitespace() || c == '\u{feff}' {
                Some('_')
            } else {
                Some(c)
            }
        })
        .collect()
}
fn bake_track<const N: usize>(
    keys: &[fbx_rs::BakedKey<N>],
    begin: f64,
    end: f64,
) -> Result<Track<N>> {
    if keys.is_empty() {
        return bad("empty baked channel");
    }
    let mut previous = None;
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        if k.flags & 7 != 0
            || !k.time.is_finite()
            || k.time < begin
            || k.time > end
            || previous.is_some_and(|p| p >= k.time)
            || k.value.iter().any(|v| !v.is_finite())
        {
            return refuse("unrepresented baked key interpolation/time");
        }
        previous = Some(k.time);
        out.push(Key {
            time: k.time - begin,
            value: k.value,
            in_tangent: None,
            out_tangent: None,
        });
    }
    Ok(Track {
        interpolation: Interpolation::Linear,
        keys: out,
    })
}
pub(crate) fn ordinary_node_scene(d: &raw::Diagnostic, bytes: &[u8]) -> Result<(Scene, FrameRate)> {
    let s = &d.scene;
    let source_units = s.settings().unit_meters();
    if !source_units.is_finite() || source_units <= 0. {
        return refuse("source scale");
    }
    let frame_rate = m2m_fbx_scene::source_time::qualified_frame_rate(d)
        .map_err(|e| TransferError::Unsupported(e.detail()))?;
    let fps = f64::from(frame_rate.numerator) / f64::from(frame_rate.denominator);
    if fps > 240. {
        return refuse("source frame rate exceeds bounded animation sampling rate");
    }
    let mut out = Scene {
        source: SourceIdentity {
            format: "FBX".into(),
            version: d.evidence.version.to_string(),
            content_sha256: Some(Sha256::digest(bytes).into()),
            space: Some(SourceSpace {
                right: source_axis(d, b"CoordAxis", b"CoordAxisSign")?,
                up: source_axis(d, b"UpAxis", b"UpAxisSign")?,
                forward: source_axis(d, b"FrontAxis", b"FrontAxisSign")?,
                unit_meters: source_units,
                frame_rate: Some(frame_rate),
            }),
        },
        ..Scene::default()
    };
    let mut names = BTreeSet::new();
    let mut roots = Vec::new();
    if s.nodes().first().is_none_or(|n| {
        n.source_id().is_some()
            || n.parent().is_some()
            || Affine64(n.node_to_world().0) != Affine64::IDENTITY
    }) {
        return refuse("generated converter root");
    }
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        let Some(source) = d.nodes[i].source else {
            return refuse("generated source node");
        };
        let parent = n
            .parent()
            .ok_or(TransferError::Invalid("source node parent"))?;
        let nid = id(i)?;
        let parent = if parent == 0 {
            roots.push(nid);
            None
        } else {
            Some(id(parent)?)
        };
        let name = name(n.name());
        if name.is_empty() || !names.insert(name.clone()) || !n.visible() {
            return refuse("ambiguous or hidden source node");
        }
        out.nodes.push(Node {
            name,
            source_id: Some(source.0.to_string()),
            parent,
            local: Affine64(n.node_to_parent().0),
            instance: None,
        });
    }
    out.roots.push(RootSet {
        name: "FBX root".into(),
        roots,
    });
    out.default_root_set = Some(RootSetId::new(0));

    Ok((out, frame_rate))
}
fn step_track<const N: usize>(times: &[f64], values: impl Iterator<Item = [f64; N]>) -> Track<N> {
    Track {
        interpolation: Interpolation::Step,
        keys: times
            .iter()
            .copied()
            .zip(values)
            .map(|(time, value)| Key {
                time,
                value,
                in_tangent: None,
                out_tangent: None,
            })
            .collect(),
    }
}
fn mixed_keys_v3(times: &[f64], values: &[PerPropertyKey]) -> Result<Vec<Key<3>>> {
    let mut out = Vec::with_capacity(times.len());
    for (i, &time) in times.iter().enumerate() {
        match values.get(i) {
            Some(PerPropertyKey::V3(v)) => out.push(Key {
                time,
                value: *v,
                in_tangent: None,
                out_tangent: None,
            }),
            _ => return bad("mixed channel width mismatch"),
        }
    }
    Ok(out)
}
fn mixed_keys_v4(times: &[f64], values: &[PerPropertyKey]) -> Result<Vec<Key<4>>> {
    let mut out = Vec::with_capacity(times.len());
    for (i, &time) in times.iter().enumerate() {
        match values.get(i) {
            Some(PerPropertyKey::V4(v)) => out.push(Key {
                time,
                value: *v,
                in_tangent: None,
                out_tangent: None,
            }),
            _ => return bad("mixed channel width mismatch"),
        }
    }
    Ok(out)
}
fn mixed_source_clip(plan: crate::step_animation_source::PerPropertyPlan) -> Result<AnimationClip> {
    let mut channels = Vec::new();
    for ch in &plan.channels {
        let node = id(ch.node)?;
        let interpolation = match ch.mode {
            ChannelMode::Step => Interpolation::Step,
            ChannelMode::Linear => Interpolation::Linear,
        };
        let values = match ch.property.as_slice() {
            b"Lcl Translation" => ChannelValue::Translation(Track {
                interpolation,
                keys: mixed_keys_v3(&ch.times, &ch.values)?,
            }),
            b"Lcl Rotation" => ChannelValue::Rotation(Track {
                interpolation,
                keys: mixed_keys_v4(&ch.times, &ch.values)?,
            }),
            b"Lcl Scaling" => ChannelValue::Scale(Track {
                interpolation,
                keys: mixed_keys_v3(&ch.times, &ch.values)?,
            }),
            _ => return bad("mixed channel property"),
        };
        channels.push(Channel { node, values });
    }
    if channels.is_empty() {
        return bad("mixed source has no playable channels");
    }
    Ok(AnimationClip {
        name: plan.name,
        duration: plan.duration,
        provenance: ClipProvenance::Authored,
        channels,
    })
}

pub(crate) fn ordinary_clips(
    d: &raw::Diagnostic,
    frame_rate: FrameRate,
) -> Result<Vec<AnimationClip>> {
    ordinary_clips_impl(d, frame_rate, None)
}
/// Source-only animated morph profile. Preserve exact scalar shape keys and
/// independently baked node transforms; never approximate STEP bone curves.
pub(crate) fn ordinary_clips_with_morphs(
    d: &raw::Diagnostic,
    frame_rate: FrameRate,
    mesh_index: usize,
    mesh_node: NodeId,
) -> Result<Vec<AnimationClip>> {
    ordinary_clips_impl(d, frame_rate, Some((mesh_index, mesh_node)))
}
fn ordinary_clips_impl(
    d: &raw::Diagnostic,
    frame_rate: FrameRate,
    morph: Option<(usize, NodeId)>,
) -> Result<Vec<AnimationClip>> {
    let s = &d.scene;
    let fps = f64::from(frame_rate.numerator) / f64::from(frame_rate.denominator);
    let mut clips = Vec::new();
    let mut options = fbx_rs::BakeOptions::default();
    options.key_reduction_enabled = false;
    options.trim_start_time = false;
    options.resample_rate = fps;
    options.max_keys = 250_000;
    options.max_allocation = 64 << 20;
    options.max_evaluation_work = 20_000_000;
    for (i, stack) in s.animation_stacks().iter().enumerate() {
        let morph_track = if let Some((mesh, _)) = morph {
            m2m_fbx_scene::morph_animation::project_morph_track(d, mesh, i)
                .map_err(TransferError::Unsupported)?
        } else {
            None
        };
        let morph_aliases = if let Some((mesh, _)) = morph {
            m2m_fbx_scene::morph_animation::redundant_geometry_morph_bindings(d, mesh, i)
                .map_err(TransferError::Unsupported)?
        } else {
            BTreeSet::new()
        };
        if morph_track.is_some() {
            for &li in &stack.layers {
                for b in &s.animation_layers()[li].bindings {
                    if b.property == b"DeformPercent"
                        || morph_aliases.contains(&(b.source_id, b.property.clone()))
                    {
                        continue;
                    }
                    if !matches!(
                        b.property.as_slice(),
                        b"Lcl Translation" | b"Lcl Rotation" | b"Lcl Scaling"
                    ) {
                        return refuse("unknown animated property in morph take");
                    }
                    for &ci in s.animation_values()[b.value].curves.iter().flatten() {
                        if s.animation_curves()[ci]
                            .keys
                            .iter()
                            .take(s.animation_curves()[ci].keys.len().saturating_sub(1))
                            .any(|k| {
                                matches!(
                                    k.interpolation,
                                    fbx_rs::Interpolation::ConstantPrevious
                                        | fbx_rs::Interpolation::ConstantNext
                                )
                            })
                        {
                            return refuse("STEP bone channels in animated morph take require exact mixed planner");
                        }
                    }
                }
            }
        }
        // True per-property mixed STEP/LINEAR source: when the uniform
        // planner refuses mixed content, the per-property route produces the
        // exact per-channel verdict. Its typed refusals re-validate every
        // uniform gate and are at least as precise; with no representable
        // mixed content the uniform error stands (re-produced below).
        if morph_track.is_none() && crate::step_animation_source::plan_uniform_step(d, i).is_err() {
            if let Some(plan) = crate::step_animation_source::plan_per_property(d, i)? {
                clips.push(mixed_source_clip(plan)?);
                continue;
            }
        }
        if let Some(plan) = if morph_track.is_none() {
            crate::step_animation_source::plan_uniform_step(d, i)?
        } else {
            None
        } {
            let mut channels = Vec::new();
            let layer_ids = stack
                .layers
                .iter()
                .map(|&id| raw::SourceId(s.animation_layers()[id].source_id))
                .collect::<BTreeSet<_>>();
            let near = |x: &[f64], y: &[f64]| x.iter().zip(y).all(|(x, y)| (x - y).abs() <= 1e-10);
            for entry in plan.nodes {
                let node = id(entry.node)?;
                // Preserve authored channels, plus only genuinely affected
                // indirect local channels (e.g. pivot/inherit compensation).
                // Unanimated nodes do not acquire a fake static track.
                let authored = |property: &[u8]| {
                    d.tracks.iter().any(|t| {
                        layer_ids.contains(&t.layer)
                            && t.target_node == Some(entry.node)
                            && t.property == property
                    })
                };
                let rest = s.nodes()[entry.node].local_transform();
                if authored(b"Lcl Translation")
                    || entry
                        .samples
                        .iter()
                        .any(|t| !near(&t.translation, &rest.translation))
                {
                    channels.push(Channel {
                        node,
                        values: ChannelValue::Translation(step_track(
                            &plan.times,
                            entry.samples.iter().map(|t| t.translation),
                        )),
                    });
                }
                if authored(b"Lcl Rotation")
                    || entry.samples.iter().any(|t| {
                        !near(&t.rotation, &rest.rotation)
                            && !near(&t.rotation, &rest.rotation.map(|v| -v))
                    })
                {
                    channels.push(Channel {
                        node,
                        values: ChannelValue::Rotation(step_track(
                            &plan.times,
                            entry.samples.iter().map(|t| t.rotation),
                        )),
                    });
                }
                if authored(b"Lcl Scaling")
                    || entry.samples.iter().any(|t| !near(&t.scale, &rest.scale))
                {
                    channels.push(Channel {
                        node,
                        values: ChannelValue::Scale(step_track(
                            &plan.times,
                            entry.samples.iter().map(|t| t.scale),
                        )),
                    });
                }
            }
            if channels.is_empty() {
                return bad("STEP source has no playable channels");
            }
            clips.push(AnimationClip {
                name: plan.name,
                duration: plan.duration,
                provenance: ClipProvenance::Authored,
                channels,
            });
            continue;
        }
        let bake = s
            .bake_animation(Some(i), &options)
            .map_err(|_| TransferError::Unsupported("bounded actual animation bake"))?;
        if morph_track.is_none() && !bake.properties.is_empty() {
            return refuse("nontransform animated property");
        }
        if morph_track.is_some() {
            let ids = stack
                .layers
                .iter()
                .flat_map(|&li| s.animation_layers()[li].bindings.iter())
                .filter(|b| {
                    b.property == b"DeformPercent"
                        || morph_aliases.contains(&(b.source_id, b.property.clone()))
                })
                .map(|b| (b.source_id, b.property.clone()))
                .collect::<BTreeSet<_>>();
            let actual = bake
                .properties
                .iter()
                .map(|p| (p.source_id, p.name.clone()))
                .collect::<BTreeSet<_>>();
            if actual != ids || bake.properties.len() != ids.len() {
                return refuse("baked morph property source inventory mismatch");
            }
        }
        // The real historical loader emits the empty take as zero tracks;
        // it does not represent a playable animation. Omit only empty takes.
        if bake.nodes.is_empty() && morph_track.is_none() {
            continue;
        }
        let begin = bake.playback_time_begin;
        let end = bake.playback_time_end;
        if begin != stack.time_begin || end != stack.time_end || bake.playback_duration <= 0. {
            return bad("animation playback range");
        }
        let mut channels = Vec::new();
        for n in &bake.nodes {
            let node = id(n.node)?;
            channels.push(Channel {
                node,
                values: ChannelValue::Translation(bake_track(&n.translation_keys, begin, end)?),
            });
            channels.push(Channel {
                node,
                values: ChannelValue::Rotation(bake_track(&n.rotation_keys, begin, end)?),
            });
            channels.push(Channel {
                node,
                values: ChannelValue::Scale(bake_track(&n.scale_keys, begin, end)?),
            });
        }
        if let Some(track) = morph_track {
            let (_, node) =
                morph.ok_or(TransferError::Invalid("animated morph mesh node identity"))?;
            channels.push(Channel {
                node,
                values: ChannelValue::MorphWeights(track),
            });
        }
        clips.push(AnimationClip {
            name: stack.name.clone(),
            duration: bake.playback_duration,
            provenance: ClipProvenance::Baked {
                source_take: stack.name.clone(),
                sample_rate: Some(frame_rate),
            },
            channels,
        });
    }

    Ok(clips)
}

#[derive(Debug, Serialize)]
pub struct SkeletonAnimationTransfer {
    pub schema_version: u32,
    pub geometry: crate::StaticTransfer,
    pub node_trs: Vec<Trs>,
    pub authored_bone_nodes: Vec<usize>,
    pub clips: Vec<crate::animation::ClipTransfer>,
}
pub fn decode_skeleton_animation(bytes: &[u8]) -> Result<SkeletonAnimationTransfer> {
    if bytes.is_empty() || bytes.len() > crate::MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let d = raw::acquire(bytes).map_err(|e| {
        TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e))
    })?;
    decode_skeleton_animation_diagnostic(&d, bytes)
}
pub(crate) fn decode_skeleton_animation_diagnostic(
    d: &raw::Diagnostic,
    bytes: &[u8],
) -> Result<SkeletonAnimationTransfer> {
    let s = &d.scene;
    if !s.meshes().is_empty()
        || !s.skin_deformers().is_empty()
        || !s.skin_clusters().is_empty()
        || !s.blend_deformers().is_empty()
        || !s.cameras().is_empty()
        || !s.lights().is_empty()
        || !s.materials().is_empty()
        || !s.textures().is_empty()
        || !s.warnings().is_empty()
        || !s.unsupported().is_empty()
    {
        return refuse(
            "skeleton-only animation source requires no mesh/skin or extra scene attributes",
        );
    }
    let mut bones = BTreeSet::new();
    for b in s.bones() {
        for &n in &b.instances {
            if !bones.insert(id(n)?.index()) {
                return bad("duplicate authored skeleton bone");
            }
        }
    }
    if bones.is_empty() {
        return refuse("no authored skeleton bones");
    }
    let (mut out, rate) = ordinary_node_scene(d, bytes)?;
    out.clips = ordinary_clips(d, rate)?;
    if out.clips.is_empty() {
        return refuse("no playable skeleton animation");
    }
    let v = out
        .validate(&Limits::default())
        .map_err(|_| TransferError::Invalid("canonical skeleton animation validation"))?;
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        if v.world(id(i)?)
            .is_none_or(|w| w.max_abs_difference(Affine64(n.node_to_world().0)) > 1e-6)
        {
            return bad("source skeleton world hierarchy");
        }
    }
    let geometry = project_geometry(
        &v,
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        false,
        true,
    )?;
    let node_trs = v
        .scene()
        .nodes
        .iter()
        .map(|n| trs(n.local))
        .collect::<Result<Vec<_>>>()?;
    let clips = crate::animation::project_animations(&v)
        .map_err(|_| TransferError::Unsupported("source skeleton animation transfer"))?;
    Ok(SkeletonAnimationTransfer {
        schema_version: 5,
        geometry,
        node_trs,
        authored_bone_nodes: bones.into_iter().collect(),
        clips,
    })
}
// Public synthetic source fixture. Expectations below are the independently
// inspected raw FBX records, not a cached native transfer or former asset data:
// 65 authored LimbNodes + one Null armature, 198 transform bindings,
// 594 component curves × 61 keys, exact KTime start/stop and 2 s duration.
#[cfg(test)]
pub(crate) mod owned_interchange_fixture {
    use super::*;
    use fbx_rs::Interpolation;
    pub(crate) const LINEAR: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/owned-multijoint-linear.fbx");
    pub(crate) const STEP: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/owned-multijoint-step.fbx");
    pub(crate) const NTSC: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/owned-multijoint-rate-ntsc.fbx");
    pub(crate) const NTSC120: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/owned-multijoint-rate-ntsc120.fbx");
    pub(crate) const START: i64 = 1_539_538_600;
    pub(crate) const STOP: i64 = 93_911_854_600;
    pub(crate) const RAW_CURVES: usize = 594;
    pub(crate) const RAW_KEYS: usize = 36_234;

    pub(crate) fn assert_raw(
        bytes: &[u8],
        mode: i32,
        interpolation: Interpolation,
    ) -> raw::Diagnostic {
        let file = match (mode, interpolation) {
            (6, Interpolation::Linear) => "owned-multijoint-linear.fbx",
            (6, Interpolation::ConstantPrevious) => "owned-multijoint-step.fbx",
            (9, Interpolation::Linear) => "owned-multijoint-rate-ntsc.fbx",
            (18, Interpolation::Linear) => "owned-multijoint-rate-ntsc120.fbx",
            _ => panic!("unexpected synthetic fixture clock/interpolation"),
        };
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owned-interchange/owned-fixtures-source-manifest.json"
        ))
        .unwrap();
        assert_eq!(
            manifest["files"][file]["bytes"].as_u64(),
            Some(bytes.len() as u64)
        );
        let sha = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert_eq!(
            manifest["files"][file]["sha256"].as_str(),
            Some(sha.as_str())
        );
        let d = raw::acquire(bytes).unwrap();
        let s = &d.scene;
        assert!(s.meshes().is_empty());
        assert_eq!(s.bones().len(), 65);
        assert_eq!(s.nodes().len(), 67); // includes converter root and authored Null
        let actual_mode = d
            .evidence
            .settings
            .iter()
            .find(|p| p.name == b"TimeMode")
            .unwrap();
        assert!(matches!(actual_mode.values.first(), Some(Scalar::I32(x)) if *x == mode));
        assert_eq!(s.animation_stacks().len(), 1);
        let stack = &s.animation_stacks()[0];
        assert!((stack.time_begin - START as f64 / 46_186_158_000.0).abs() < 1e-12);
        assert!((stack.time_end - STOP as f64 / 46_186_158_000.0).abs() < 1e-12);
        assert_eq!(stack.layers.len(), 1);
        assert_eq!(s.animation_layers()[stack.layers[0]].bindings.len(), 198);
        assert_eq!(s.animation_curves().len(), RAW_CURVES);
        assert_eq!(
            s.animation_curves()
                .iter()
                .map(|c| c.keys.len())
                .sum::<usize>(),
            RAW_KEYS
        );
        // The independent Blender raw-record oracle records the exported
        // integer ticks, including the actual five one-tick rounding offsets.
        let expected_ticks = manifest["raw_curve_key_ticks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tick| tick.as_i64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(expected_ticks.len(), 61);
        assert_eq!(expected_ticks.first(), Some(&START));
        assert_eq!(expected_ticks.last(), Some(&STOP));
        assert!(expected_ticks.windows(2).all(|pair| pair[0] < pair[1]));
        let mut varying = 0;
        for curve in s.animation_curves() {
            assert_eq!(curve.keys.len(), 61);
            for (i, key) in curve.keys.iter().enumerate() {
                assert_eq!(key.ticks, expected_ticks[i]);
                assert!(key.value.is_finite());
                assert_eq!(key.interpolation, interpolation);
            }
            if curve
                .keys
                .iter()
                .any(|key| (key.value - curve.keys[0].value).abs() > 1e-4)
            {
                varying += 1;
            }
        }
        assert_eq!(
            varying, 198,
            "independently observed varying component curves"
        );
        d
    }

    pub(crate) fn assert_transfer(t: &SkeletonAnimationTransfer, mode: &str) {
        assert_eq!(t.schema_version, 5);
        assert!(t.geometry.meshes.is_empty());
        assert_eq!(t.geometry.nodes.len(), 66);
        assert_eq!(t.authored_bone_nodes.len(), 65);
        assert_eq!(t.clips.len(), 1);
        let clip = &t.clips[0];
        assert!((clip.duration - 2.0).abs() < 2e-5);
        assert_eq!(clip.channels.len(), 198); // all 66 authored TRS bundles, not merely bones
        let mut properties = BTreeSet::new();
        let mut moving_rotations = 0;
        let mut moving_root = false;
        for channel in &clip.channels {
            assert_eq!(channel.interpolation, mode);
            assert!(properties.insert((channel.node, channel.property)));
            assert!(!channel.keys.is_empty());
            assert!(channel
                .keys
                .iter()
                .flat_map(|key| &key.value)
                .all(|x| x.is_finite()));
            assert!((channel.keys[0].time).abs() < 2e-5);
            assert!((channel.keys.last().unwrap().time - clip.duration).abs() < 2e-5);
            if channel.property == "rotation" && t.authored_bone_nodes.contains(&channel.node) {
                let first = &channel.keys[0].value;
                if channel.keys.iter().any(|key| {
                    let dot: f64 = first.iter().zip(&key.value).map(|(x, y)| x * y).sum();
                    dot.abs() < 1.0 - 1e-6
                }) {
                    moving_rotations += 1;
                }
            }
            if channel.property == "translation"
                && t.geometry.nodes[channel.node].name == "mixamorigHips"
            {
                let first = &channel.keys[0].value;
                moving_root = channel.keys.iter().any(|key| {
                    first
                        .iter()
                        .zip(&key.value)
                        .any(|(x, y)| (x - y).abs() > 1e-4)
                });
            }
        }
        for node in 0..t.geometry.nodes.len() {
            for property in ["translation", "rotation", "scale"] {
                assert!(properties.contains(&(node, property)));
            }
        }
        assert_eq!(moving_rotations, 65, "every authored bone rotates");
        assert!(moving_root, "authored root motion must survive");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_one_bone_step_skeleton_has_no_fake_mesh_or_bind() {
        let transfer =
            decode_skeleton_animation(include_bytes!("../tests/fixtures/one-bone-native-step.fbx"))
                .unwrap();
        assert_eq!(transfer.schema_version, 5);
        assert!(transfer.geometry.meshes.is_empty());
        assert_eq!(transfer.authored_bone_nodes, vec![0]);
        assert_eq!(transfer.clips.len(), 1);
        assert_eq!(transfer.clips[0].duration, 1.);
        assert_eq!(transfer.clips[0].channels.len(), 1);
        if let Some(path) = std::env::var_os("M2M_FBX_ONE_BONE_DTO_OUTPUT") {
            std::fs::write(path, serde_json::to_vec(&transfer).unwrap()).unwrap();
        }
        assert!(transfer.clips[0]
            .channels
            .iter()
            .all(|c| c.interpolation == "step"));
        assert!(decode_skeleton_animation(include_bytes!(
            "../tests/fixtures/generic-textured-skin-associate.fbx"
        ))
        .is_err());
    }
    #[test]
    fn actual_owned_native_skeleton_linear_and_step_sources() {
        use owned_interchange_fixture as owned;
        for (bytes, mode, interpolation) in [
            (owned::LINEAR, "linear", fbx_rs::Interpolation::Linear),
            (owned::STEP, "step", fbx_rs::Interpolation::ConstantPrevious),
        ] {
            owned::assert_raw(bytes, 6, interpolation);
            let transfer = decode_skeleton_animation(bytes).unwrap();
            owned::assert_transfer(&transfer, mode);
            if mode == "linear" {
                assert!(matches!(
                    &transfer.clips[0].provenance,
                    crate::animation::Provenance::Baked {
                        sample_rate: Some([30, 1]),
                        ..
                    }
                ));
            } else {
                assert!(matches!(
                    &transfer.clips[0].provenance,
                    crate::animation::Provenance::Authored
                ));
            }
        }
    }
    #[test]
    fn actual_independent_blender_fractional_static_clocks() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let oracle: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("source-time-rates.json")).unwrap(),
        )
        .unwrap();
        for (name, numerator, denominator) in [
            ("generic-static-rate-ntsc-drop.fbx", 30_000, 1001),
            ("generic-static-rate-ntsc.fbx", 30_000, 1001),
            ("generic-static-rate-film-ntsc.fbx", 24_000, 1001),
            ("generic-static-rate-ntsc60.fbx", 60_000, 1001),
            ("generic-static-rate-custom-decimal.fbx", 51, 2),
            ("generic-static-rate-ntsc120.fbx", 120_000, 1001),
        ] {
            let bytes = std::fs::read(fixtures.join(name)).unwrap();
            let (_, source) =
                m2m_fbx_scene::static_import::import_static_material_geometry(&bytes).unwrap();
            let frame = source
                .validated()
                .scene()
                .source
                .space
                .as_ref()
                .unwrap()
                .frame_rate
                .unwrap();
            assert_eq!(
                frame,
                FrameRate {
                    numerator,
                    denominator
                },
                "{name}"
            );
            let measured = oracle[name]["blender_fps"].as_f64().unwrap()
                / oracle[name]["blender_fps_base"].as_f64().unwrap();
            assert!((measured - f64::from(numerator) / f64::from(denominator)).abs() < 1e-5);
            // Actual material/geometry normal route must also admit.
            assert!(
                crate::generic_static_scene::decode_generic_static_material(&bytes).is_ok(),
                "{name}"
            );
        }
        let bytes =
            std::fs::read(fixtures.join("generic-static-rate-unsupported-mode19.fbx")).unwrap();
        assert!(matches!(
            m2m_fbx_scene::static_import::import_static_material_geometry(&bytes),
            Err(m2m_fbx_scene::static_editor::ImportError::SourceTime(
                m2m_fbx_scene::source_time::FrameRateError::UnsupportedMode
            ))
        ));
    }

    #[test]
    fn actual_owned_fractional_skeleton_clock_variants_preserve_raw_curves() {
        use owned_interchange_fixture as owned;
        let baseline = owned::assert_raw(owned::LINEAR, 6, fbx_rs::Interpolation::Linear);
        for (bytes, mode, numerator) in [(owned::NTSC, 9, 30_000), (owned::NTSC120, 18, 120_000)] {
            let raw = owned::assert_raw(bytes, mode, fbx_rs::Interpolation::Linear);
            // Independently measured raw KTime span remains 2 seconds. These
            // are authored clock variants, not a claim of new Blender import
            // frame-range readback, which is deliberately not fabricated.
            assert_eq!(
                m2m_fbx_scene::source_time::qualified_frame_rate(&raw).unwrap(),
                FrameRate {
                    numerator,
                    denominator: 1001
                }
            );
            for (before, after) in baseline
                .scene
                .animation_curves()
                .iter()
                .zip(raw.scene.animation_curves())
            {
                assert_eq!(before.source_id, after.source_id);
                for (a, b) in before.keys.iter().zip(&after.keys) {
                    assert_eq!(a.ticks, b.ticks);
                    assert_eq!(a.value.to_bits(), b.value.to_bits());
                    assert_eq!(a.interpolation, b.interpolation);
                }
            }
            let transfer = decode_skeleton_animation(bytes).unwrap();
            owned::assert_transfer(&transfer, "linear");
            assert!(
                matches!(&transfer.clips[0].provenance, crate::animation::Provenance::Baked {
                sample_rate: Some([n, 1001]), .. } if *n == numerator)
            );
        }
    }
}
