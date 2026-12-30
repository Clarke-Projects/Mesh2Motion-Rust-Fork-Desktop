use super::*;

pub(super) fn map_skins(
    glb: &Glb,
    scene: &mut Scene,
    budget: &mut Budget,
    lim: &Limits,
) -> Result<()> {
    for (i, skin) in array(glb.json(), "skins", "/")?.iter().enumerate() {
        let at = format!("/skins/{i}");
        known(
            skin,
            &["name", "joints", "skeleton", "inverseBindMatrices"],
            &at,
        )?;
        let nodes = array(skin, "joints", &at)?;
        reserve(&mut budget.refs, nodes.len(), lim.references, &at)?;
        let joints = nodes
            .iter()
            .map(|n| id(integer(n, &at)?, scene.nodes.len(), &at).map(NodeId::new))
            .collect::<Result<Vec<_>>>()?;
        let source = opt_index(skin, "inverseBindMatrices", &at)?.ok_or_else(|| {
            unsupported(
                &at,
                "strict profile requires explicit inverse-bind matrices",
            )
        })?;
        let meta = accessor(glb, source, "MAT4", &at)?;
        if meta.count != joints.len() {
            return Err(bad(
                &at,
                "inverse bind palette count differs from joint count",
            ));
        }
        reserve(&mut budget.refs, meta.count, lim.references, &at)?;
        let palette = floats::<16>(glb, meta, &at, false)?
            .into_iter()
            .map(|m| affine(m, &at))
            .collect::<Result<_>>()?;
        scene.skins.push(Skin {
            name: name(skin, &at)?,
            joints,
            skeleton_root: opt_index(skin, "skeleton", &at)?
                .map(|i| id(i, scene.nodes.len(), &at).map(NodeId::new))
                .transpose()?,
            inverse_bind_palette: Some(palette),
        });
    }
    Ok(())
}

pub(super) fn map_animation(
    glb: &Glb,
    scene: &mut Scene,
    budget: &mut Budget,
    lim: &Limits,
) -> Result<()> {
    let source_nodes = array(glb.json(), "nodes", "/")?;
    for (i, clip) in array(glb.json(), "animations", "/")?.iter().enumerate() {
        let at = format!("/animations/{i}");
        known(clip, &["name", "channels", "samplers"], &at)?;
        let samplers = array(clip, "samplers", &at)?;
        let channels = array(clip, "channels", &at)?;
        reserve(&mut budget.refs, channels.len(), lim.references, &at)?;
        if channels.is_empty() {
            return Err(bad(&at, "empty animation"));
        }
        let mut used = vec![false; samplers.len()];
        let mut out = Vec::with_capacity(channels.len());
        let mut duration = 0.0_f64;
        for (c, channel) in channels.iter().enumerate() {
            let at = format!("{at}/channels/{c}");
            known(channel, &["sampler", "target"], &at)?;
            let index = required_index(channel, "sampler", &at)?;
            let sampler = samplers
                .get(index)
                .ok_or_else(|| bad(&at, "missing animation sampler"))?;
            used[index] = true;
            known(sampler, &["input", "output", "interpolation"], &at)?;
            let target = channel
                .get("target")
                .ok_or_else(|| bad(&at, "missing channel target"))?;
            known(target, &["node", "path"], &at)?;
            let node = id(required_index(target, "node", &at)?, scene.nodes.len(), &at)?;
            if source_nodes[node as usize].get("matrix").is_some() {
                return Err(unsupported(
                    &at,
                    "animated matrix node cannot be represented faithfully",
                ));
            }
            let interpolation = match sampler.get("interpolation").map(|v| v.as_str()) {
                None | Some(Some("LINEAR")) => Interpolation::Linear,
                Some(Some("STEP")) => Interpolation::Step,
                Some(Some("CUBICSPLINE")) => Interpolation::CubicSpline,
                _ => return Err(unsupported(&at, "unsupported interpolation")),
            };
            let times_meta = accessor(glb, required_index(sampler, "input", &at)?, "SCALAR", &at)?;
            reserve(&mut budget.keys, times_meta.count, lim.animation_keys, &at)?;
            let times = floats::<1>(glb, times_meta, &at, false)?;
            let mut last = None;
            for &[t] in &times {
                if t < 0. || last.is_some_and(|p| t <= p) {
                    return Err(bad(
                        &at,
                        "animation time not strictly increasing and nonnegative",
                    ));
                }
                last = Some(t);
            }
            duration = duration.max(last.ok_or_else(|| bad(&at, "empty animation track"))?);
            let output = required_index(sampler, "output", &at)?;
            let values = match target.get("path").and_then(Value::as_str) {
                Some("translation") => ChannelValue::Translation(track::<3>(
                    glb,
                    output,
                    "VEC3",
                    times,
                    interpolation,
                    false,
                    &at,
                )?),
                Some("scale") => ChannelValue::Scale(track::<3>(
                    glb,
                    output,
                    "VEC3",
                    times,
                    interpolation,
                    false,
                    &at,
                )?),
                Some("rotation") => ChannelValue::Rotation(track::<4>(
                    glb,
                    output,
                    "VEC4",
                    times,
                    interpolation,
                    true,
                    &at,
                )?),
                Some("weights") => {
                    let instance =
                        scene.nodes[node as usize]
                            .instance
                            .as_ref()
                            .ok_or_else(|| {
                                bad(&at, "morph weight animation target has no mesh instance")
                            })?;
                    let width = scene.meshes[instance.mesh.index()].morph_slots.len();
                    ChannelValue::MorphWeights(morph_track(
                        glb,
                        output,
                        width,
                        times,
                        interpolation,
                        budget,
                        lim,
                        &at,
                    )?)
                }
                _ => return Err(unsupported(&at, "unsupported animation target property")),
            };
            out.push(Channel {
                node: NodeId::new(node),
                values,
            });
        }
        if used.iter().any(|used| !*used) {
            return Err(unsupported(&at, "unused animation sampler would be lost"));
        }
        scene.clips.push(AnimationClip {
            name: name(clip, &at)?,
            duration,
            provenance: ClipProvenance::Authored,
            channels: out,
        });
    }
    Ok(())
}
fn track<const N: usize>(
    glb: &Glb,
    index: usize,
    shape: &str,
    times: Vec<[f64; 1]>,
    interpolation: Interpolation,
    rotation: bool,
    at: &str,
) -> Result<Track<N>> {
    let meta = accessor(glb, index, shape, at)?;
    let per_key = if interpolation == Interpolation::CubicSpline {
        3
    } else {
        1
    };
    if times.len().checked_mul(per_key) != Some(meta.count) {
        return Err(bad(at, "animation output cardinality mismatch"));
    }
    // Existing meshopt QUATERNION filter decodes normalized I16 rotation rows;
    // never silently normalize these or accept compressed cubic tangent rows.
    let quantized = rotation
        && interpolation != Interpolation::CubicSpline
        && meta.component == 5122
        && meta.normalized;
    let values = floats::<N>(glb, meta, at, quantized)?;
    // Refuse malformed nonunit quantized rotation rows even after the
    // corrected signed meshopt filter; no normalization workaround.
    if quantized
        && values
            .iter()
            .any(|q| (q.iter().map(|x| x * x).sum::<f64>() - 1.).abs() > 1e-4)
    {
        return Err(unsupported(
            at,
            "decoded quantized quaternion is not normalized; exact rotation unavailable",
        ));
    }

    let keys = times
        .into_iter()
        .zip(values.chunks_exact(per_key))
        .map(|([time], v)| {
            if per_key == 3 {
                Key {
                    time,
                    value: v[1],
                    in_tangent: Some(v[0]),
                    out_tangent: Some(v[2]),
                }
            } else {
                Key {
                    time,
                    value: v[0],
                    in_tangent: None,
                    out_tangent: None,
                }
            }
        })
        .collect();
    Ok(Track {
        interpolation,
        keys,
    })
}

#[allow(clippy::too_many_arguments)]
fn morph_track(
    glb: &Glb,
    index: usize,
    width: usize,
    times: Vec<[f64; 1]>,
    interpolation: Interpolation,
    budget: &mut Budget,
    lim: &Limits,
    at: &str,
) -> Result<MorphTrack> {
    if width == 0 {
        return Err(bad(
            at,
            "morph weight animation requires actual mesh target slots",
        ));
    }
    let meta = accessor(glb, index, "SCALAR", at)?;
    let per_key = if interpolation == Interpolation::CubicSpline {
        3
    } else {
        1
    };
    let scalar_group = width.checked_mul(per_key).ok_or_else(|| limit(at))?;
    let expected = times
        .len()
        .checked_mul(scalar_group)
        .ok_or_else(|| limit(at))?;
    if meta.count != expected {
        return Err(bad(
            at,
            "morph animation SCALAR output cardinality mismatch",
        ));
    }
    reserve(&mut budget.morph_values, expected, lim.morph_values, at)?;
    let values = floats::<1>(glb, meta, at, false)?;
    // glTF CUBICSPLINE for weights is grouped in width-sized vectors:
    // in-tangents, values, out-tangents in original slot order for each key.
    let keys = times
        .into_iter()
        .zip(values.chunks_exact(scalar_group))
        .map(|([time], group)| {
            let vector = |v: &[[f64; 1]]| v.iter().map(|[v]| *v).collect::<Vec<_>>();
            if per_key == 3 {
                MorphKey {
                    time,
                    in_tangent: Some(vector(&group[..width])),
                    weights: vector(&group[width..2 * width]),
                    out_tangent: Some(vector(&group[2 * width..])),
                }
            } else {
                MorphKey {
                    time,
                    weights: vector(group),
                    in_tangent: None,
                    out_tangent: None,
                }
            }
        })
        .collect();
    Ok(MorphTrack {
        interpolation,
        keys,
    })
}
