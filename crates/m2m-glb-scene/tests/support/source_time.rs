//! Test-only shared source-clock evaluation; no application owner or GPU state.
//! Consume actual validated model/clip and raw authored model TRS only.
use m2m_scene::{Affine64, ChannelValue, Interpolation, Track, ValidatedScene};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(crate) struct Trs {
    translation: [f64; 3],
    rotation: [f64; 4],
    scale: [f64; 3],
}
impl Trs {
    pub(crate) fn affine(self) -> Affine64 {
        // Exact xyzw from authored or sampled values, including quantization
        // residuals; do not normalize the endpoints or decompose rest matrices.
        let [x, y, z, w] = self.rotation;
        let [sx, sy, sz] = self.scale;
        let [tx, ty, tz] = self.translation;
        Affine64([
            sx * (1. - 2. * (y * y + z * z)),
            sx * 2. * (x * y + z * w),
            sx * 2. * (x * z - y * w),
            sy * 2. * (x * y - z * w),
            sy * (1. - 2. * (x * x + z * z)),
            sy * 2. * (y * z + x * w),
            sz * 2. * (x * z + y * w),
            sz * 2. * (y * z - x * w),
            sz * (1. - 2. * (x * x + y * y)),
            tx,
            ty,
            tz,
        ])
    }
}
pub(crate) fn vecn<const N: usize>(v: &Value) -> [f64; N] {
    assert_eq!(v.as_array().unwrap().len(), N);
    std::array::from_fn(|i| v[i].as_f64().unwrap())
}
pub(crate) fn source_trs(n: &Value) -> Option<Trs> {
    if n.get("matrix").is_some() {
        return None;
    }
    // glTF 2.0's specified omitted-property defaults, not guesses about
    // detached animation rest values or a reconstructed rig.
    Some(Trs {
        translation: n.get("translation").map_or([0.; 3], vecn),
        rotation: n.get("rotation").map_or([0., 0., 0., 1.], vecn),
        scale: n.get("scale").map_or([1.; 3], vecn),
    })
}
pub(crate) fn slerp(a: [f64; 4], mut b: [f64; 4], t: f64) -> [f64; 4] {
    // Match the pinned source clip playback semantics, not editor document
    // Slerp (which deliberately normalizes its authored endpoints).
    if a == b || t == 0. {
        return a;
    }
    if t == 1. {
        return b;
    }
    let mut dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    if dot < 0. {
        b = b.map(|x| -x);
        dot = -dot;
    }
    if dot < 0.9995 {
        let theta = dot.acos();
        let sn = theta.sin();
        let l = ((1. - t) * theta).sin() / sn;
        let r = (t * theta).sin() / sn;
        std::array::from_fn(|i| a[i] * l + b[i] * r)
    } else {
        let q: [f64; 4] = std::array::from_fn(|i| a[i] * (1. - t) + b[i] * t);
        let inv = 1. / q.iter().map(|x| x * x).sum::<f64>().sqrt();
        q.map(|x| x * inv)
    }
}
pub(crate) fn sample<const N: usize>(
    track: &Track<N>,
    time: f64,
    interpolate: impl Fn([f64; N], [f64; N], f64) -> [f64; N],
) -> Result<[f64; N], &'static str> {
    if !time.is_finite() || track.keys.is_empty() {
        return Err("invalid time/track");
    }
    if track.interpolation == Interpolation::CubicSpline {
        return Err("cubic not admitted by this source profile");
    }
    let upper = track.keys.partition_point(|k| k.time <= time);
    let value = if upper == 0 {
        track.keys[0].value
    } else if upper == track.keys.len()
        || track.interpolation == Interpolation::Step
        || track.keys[upper - 1].time == time
    {
        track.keys[upper - 1].value
    } else {
        let a = &track.keys[upper - 1];
        let b = &track.keys[upper];
        interpolate(a.value, b.value, (time - a.time) / (b.time - a.time))
    };
    value
        .iter()
        .all(|v| v.is_finite())
        .then_some(value)
        .ok_or("nonfinite sample")
}
pub(crate) fn lerp<const N: usize>(a: [f64; N], b: [f64; N], t: f64) -> [f64; N] {
    std::array::from_fn(|i| a[i] * (1. - t) + b[i] * t)
}
pub(crate) fn evaluate(
    model: &ValidatedScene,
    rest: &[Option<Trs>],
    clip: &m2m_scene::AnimationClip,
    time: f64,
) -> Result<Vec<Affine64>, &'static str> {
    if !time.is_finite() || !(0. ..=clip.duration).contains(&time) {
        return Err("time outside clip");
    }
    let nodes = &model.scene().nodes;
    if rest.len() != nodes.len() {
        return Err("source node coverage");
    }
    let mut tr = rest.to_vec();
    for channel in &clip.channels {
        let target = tr
            .get_mut(channel.node.index())
            .and_then(Option::as_mut)
            .ok_or("matrix or missing target")?;
        match &channel.values {
            ChannelValue::Translation(t) => target.translation = sample(t, time, lerp)?,
            ChannelValue::Rotation(t) => target.rotation = sample(t, time, slerp)?,
            ChannelValue::Scale(t) => target.scale = sample(t, time, lerp)?,
            ChannelValue::MorphWeights(_) => {
                return Err("morph is outside this world-only profile")
            }
        }
    }
    let local = nodes
        .iter()
        .zip(tr)
        .map(|(n, t)| t.map_or(n.local, Trs::affine))
        .collect::<Vec<_>>();
    // Already structurally validated acyclic, bounded-depth source graph;
    // memoized parent-first traversal preserves source index order.
    fn world(
        i: usize,
        nodes: &[m2m_scene::Node],
        local: &[Affine64],
        out: &mut [Option<Affine64>],
    ) -> Result<Affine64, &'static str> {
        if let Some(v) = out[i] {
            return Ok(v);
        }
        let v = if let Some(p) = nodes[i].parent {
            world(p.index(), nodes, local, out)?.compose(local[i])
        } else {
            local[i]
        };
        if !v.finite() {
            return Err("nonfinite composed world");
        }
        out[i] = Some(v);
        Ok(v)
    }
    let mut worlds = vec![None; nodes.len()];
    for i in 0..nodes.len() {
        world(i, nodes, &local, &mut worlds)?;
    }
    worlds
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("incomplete worlds")
}
pub(crate) fn attest(model: &ValidatedScene, clip: &ValidatedScene) -> Result<(), &'static str> {
    let (m, c) = (model.scene(), clip.scene());
    if m.skins.len() != 1
        || c.skins.len() != 1
        || c.clips.len() != 1
        || m.skins[0].joints != c.skins[0].joints
    {
        return Err("detached skin/clip mismatch");
    }
    let joints: BTreeSet<_> = m.skins[0].joints.iter().copied().collect();
    for &id in &joints {
        let a = &m.nodes[id.index()];
        let b = &c.nodes[id.index()];
        if a.source_id != b.source_id || a.name != b.name {
            return Err("joint identity");
        }
        // Clip and model have different non-joint ancestors. Only the
        // model hierarchy is composed. A joint-parent link must agree.
        if a.parent.filter(|p| joints.contains(p)) != b.parent.filter(|p| joints.contains(p)) {
            return Err("joint parent identity");
        }
    }
    if c.clips[0]
        .channels
        .iter()
        .any(|ch| !joints.contains(&ch.node))
    {
        return Err("non-joint target");
    }
    Ok(())
}
