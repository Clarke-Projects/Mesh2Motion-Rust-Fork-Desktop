//! First exact source FBX animated bind scene. Pinned authored graph plus
//! actual bounded codec bake; samples are explicitly Baked provenance, not
//! reconstructed source authored curves. No invented timing or node names.
use crate::{animation::project_animations, known_skin_scene::decode_known_rest_scene};
use m2m_fbx_scene::{animation_graph::project_known_animation, node_graph::KnownGraphFixture};
use m2m_scene::*;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
use std::collections::BTreeMap;

#[derive(Debug)]
pub enum KnownAnimationError {
    Unapproved,
    Evidence(&'static str),
    Validation(SceneError),
}
fn evidence<T>(s: &'static str) -> Result<T, KnownAnimationError> {
    Err(KnownAnimationError::Evidence(s))
}
fn track<const N: usize>(
    keys: &[fbx_rs::BakedKey<N>],
    begin: f64,
    end: f64,
) -> Result<Track<N>, KnownAnimationError> {
    if keys.is_empty() {
        return evidence("missing actual baked channel");
    }
    let mut previous = None;
    let keys = keys
        .iter()
        .map(|k| {
            // Authored linear source fixture only. Any discontinuous baked flag
            // or duplicate timestamp is a typed refusal, not silently resampled.
            if k.flags & 7 != 0
                || !k.time.is_finite()
                || k.time < begin
                || k.time > end
                || previous.is_some_and(|p| k.time <= p)
                || k.value.iter().any(|v| !v.is_finite())
            {
                return evidence("unqualified baked key semantics");
            }
            previous = Some(k.time);
            Ok(Key {
                time: k.time - begin,
                value: k.value,
                in_tangent: None,
                out_tangent: None,
            })
        })
        .collect::<Result<Vec<_>, KnownAnimationError>>()?;
    Ok(Track {
        interpolation: Interpolation::Linear,
        keys,
    })
}

pub fn decode_known_animated_scene(bytes: &[u8]) -> Result<ValidatedScene, KnownAnimationError> {
    let fixture = KnownGraphFixture::Animated;
    if bytes != fixture.bytes() {
        return Err(KnownAnimationError::Unapproved);
    }
    let witness = project_known_animation(fixture, bytes)
        .map_err(|_| KnownAnimationError::Evidence("exact authored animation graph"))?;
    let [stack] = witness.stacks() else {
        return evidence("exact authored animation stack count");
    };
    let rest = decode_known_rest_scene(fixture, bytes)
        .map_err(|_| KnownAnimationError::Evidence("actual source bind rest"))?;
    let mut s = rest.scene().clone();
    let raw = editor_raw::acquire(bytes)
        .map_err(|_| KnownAnimationError::Evidence("actual bounded source acquisition"))?;
    let [actual] = raw.scene.animation_stacks() else {
        return evidence("actual stack count");
    };
    if actual.source_id != stack.raw.id
        || actual.time_begin != stack.codec_time_begin
        || actual.time_end != stack.codec_time_end
    {
        return evidence("raw/effective stack identity mismatch");
    }
    let mut options = fbx_rs::BakeOptions::default();
    options.key_reduction_enabled = false;
    options.trim_start_time = false;
    options.resample_rate = 30.;
    options.max_keys = 20_000;
    options.max_allocation = 16 << 20;
    options.max_evaluation_work = 2_000_000;
    let bake = raw
        .scene
        .bake_animation(Some(0), &options)
        .map_err(|_| KnownAnimationError::Evidence("bounded actual animation bake"))?;
    if !bake.properties.is_empty()
        || bake.playback_time_begin != actual.time_begin
        || bake.playback_time_end != actual.time_end
        || bake.playback_duration != actual.time_end - actual.time_begin
        || bake.playback_duration <= 0.
    {
        return evidence("unrepresented baked property or time range");
    }
    let ids: BTreeMap<_, _> = witness
        .graph()
        .nodes()
        .iter()
        .map(|g| {
            let id = s
                .nodes
                .iter()
                .position(|n| n.source_id.as_deref() == Some(g.source.0.to_string().as_str()))
                .ok_or(KnownAnimationError::Evidence("source node not retained"))?;
            Ok((g.effective_index, NodeId::new(id as u32)))
        })
        .collect::<Result<_, KnownAnimationError>>()?;
    let mut channels = Vec::new();
    for n in &bake.nodes {
        let id = *ids.get(&n.node).ok_or(KnownAnimationError::Evidence(
            "baked target not in source graph",
        ))?;
        channels.push(Channel {
            node: id,
            values: ChannelValue::Translation(track(
                &n.translation_keys,
                actual.time_begin,
                actual.time_end,
            )?),
        });
        channels.push(Channel {
            node: id,
            values: ChannelValue::Rotation(track(
                &n.rotation_keys,
                actual.time_begin,
                actual.time_end,
            )?),
        });
        channels.push(Channel {
            node: id,
            values: ChannelValue::Scale(track(&n.scale_keys, actual.time_begin, actual.time_end)?),
        });
    }
    if channels.is_empty() {
        return evidence("no baked channels");
    }
    s.clips.push(AnimationClip {
        name: actual.name.clone(),
        duration: bake.playback_duration,
        provenance: ClipProvenance::Baked {
            source_take: actual.name.clone(),
            sample_rate: Some(FrameRate {
                numerator: 30,
                denominator: 1,
            }),
        },
        channels,
    });
    let v = s
        .validate(&Limits::default())
        .map_err(KnownAnimationError::Validation)?;
    project_animations(&v)
        .map_err(|_| KnownAnimationError::Evidence("unrepresentable baked host times/values"))?;
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_animated_bind_source_preserves_baked_tracks_and_identity() {
        let v = decode_known_animated_scene(KnownGraphFixture::Animated.bytes()).unwrap();
        let s = v.scene();
        assert_eq!(s.bindings.len(), 1);
        assert_eq!(s.clips.len(), 1);
        assert!((s.clips[0].duration - 0.3).abs() < 1e-8);
        let wire = project_animations(&v).unwrap();
        assert_eq!(wire.len(), 1);
        assert!(wire[0].channels.iter().all(|c| c.interpolation == "linear"));
        assert!(wire[0]
            .channels
            .iter()
            .any(|c| s.nodes[c.node].name == "Child"
                && c.property == "rotation"
                && c.keys.len() > 1));
        assert!(decode_known_animated_scene(KnownGraphFixture::Bind.bytes()).is_err());
    }
}
