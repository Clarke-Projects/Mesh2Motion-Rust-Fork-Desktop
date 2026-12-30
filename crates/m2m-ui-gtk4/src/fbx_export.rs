//! Native GLB-to-normal-FBX observation. The existing Rust normal writer owns
//! the FBX format, legacy material conversion, bind validation and units.
//! Explicitly refuse attributes outside the qualified normal writer contract.
use m2m_scene::{
    Affine64, AlphaMode, BindEvidence, ChannelValue, ImageMime, Interpolation, MaterialModel,
    NodeId, TextureRole, Wrap,
};
use serde_json::{json, Value};
use std::collections::HashSet;
fn mat(a: Affine64) -> [f64; 16] {
    let p = a.0;
    [
        p[0], p[1], p[2], 0., p[3], p[4], p[5], 0., p[6], p[7], p[8], 0., p[9], p[10], p[11], 1.,
    ]
}
// glTF serializes unit quaternions as float32-rounded components. The
// native FBX Euler writer requires genuine orthogonal TRS. Normalize only
// explicitly authored quaternion TRS with measured float32 noise, never an
// arbitrary matrix/shear. Keep palette evidence untouched.
fn export_local(source: &Value, original: Affine64) -> Result<Affine64, String> {
    let Some(q) = source.get("rotation") else {
        return Ok(original);
    };
    let [x, y, z, w]: [f64; 4] =
        serde_json::from_value(q.clone()).map_err(|_| "Invalid authored rotation")?;
    let norm = x * x + y * y + z * z + w * w;
    if (norm - 1.).abs() > 3e-7 {
        return Err(
            "FBX_UNSUPPORTED: authored rotation exceeds float32 normalization envelope".into(),
        );
    }
    let [x, y, z, w] = [x, y, z, w].map(|v| v / norm.sqrt());
    let [sx, sy, sz]: [f64; 3] = source
        .get("scale")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|_| "Invalid authored scale")?
        .unwrap_or([1.; 3]);
    let [tx, ty, tz] = [original.0[9], original.0[10], original.0[11]];
    let a = Affine64([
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
    ]);
    if a.max_abs_difference(original) > 5e-7 {
        return Err("FBX_UNSUPPORTED: normalized rotation changes source local transform".into());
    }
    Ok(a)
}
fn wrap(w: Wrap) -> Result<u32, String> {
    match w {
        Wrap::Repeat => Ok(1000),
        Wrap::Clamp => Ok(1001),
        Wrap::Mirror => Err("FBX_UNSUPPORTED: mirror texture wrapping".into()),
    }
}
pub fn encode(glb: &[u8], preset: &str) -> Result<Vec<u8>, String> {
    let verified = m2m_glb_scene::decode(glb, &Default::default()).map_err(|e| e.to_string())?;
    let s = verified.scene();
    let mut textures = Vec::new();
    let mut materials = Vec::new();
    let mut image_budget = 0usize;
    for m in &s.materials {
        if matches!(m.alpha, AlphaMode::Mask { .. }) {
            return Err("FBX_UNSUPPORTED: alpha-mask threshold".into());
        }
        let (base, metal, rough, emissive, phong, shine, spec) = match m.model {
            MaterialModel::Pbr {
                base,
                metallic,
                roughness,
                emissive,
            } => (
                base,
                Some(metallic),
                Some(roughness),
                emissive,
                false,
                None,
                None,
            ),
            MaterialModel::Phong {
                diffuse,
                specular,
                shininess,
                emissive,
            } => (
                diffuse,
                None,
                None,
                emissive,
                true,
                Some(shininess),
                Some(specular[0]),
            ),
        };
        if let Some(p) = &m.gltf {
            if p.clearcoat.is_some()
                || p.specular.is_some()
                || p.ior.is_some_and(|v| v != 1.5)
                || p.occlusion_strength.is_some_and(|v| v != 1.)
            {
                return Err(
                    "FBX_UNSUPPORTED: material extensions outside normal Phong compatibility"
                        .into(),
                );
            }
        }
        let mut bindings = Vec::new();
        for b in &m.textures {
            let slot = match b.role {
                TextureRole::BaseColor => "map",
                TextureRole::Normal => "normalMap",
                TextureRole::Emissive => "emissiveMap",
                TextureRole::Occlusion => "aoMap",
                TextureRole::Specular => "specularMap",
                _ => return Err(format!("FBX_UNSUPPORTED: texture role {:?}", b.role)),
            };
            if b.rotation != 0. {
                return Err("FBX_UNSUPPORTED: rotated glTF texture compatibility".into());
            }
            let tx = &s.textures[b.texture.index()];
            let img = &s.images[tx.image.index()];
            if img.mime != ImageMime::Png {
                return Err("FBX_UNSUPPORTED: native texture PNG encoding required".into());
            }
            image_budget = image_budget
                .checked_add(img.encoded.len())
                .filter(|n| *n <= 32 * 1024 * 1024)
                .ok_or("FBX texture budget")?;
            let wraps = if let Some(id) = tx.sampler {
                let a = &s.samplers[id.index()];
                [wrap(a.wrap_u)?, wrap(a.wrap_v)?]
            } else {
                [1000, 1000]
            };
            let conversion = m2m_document::plan_fbx_texture_conversion(&[(
                0,
                m2m_document::ObservedTexture {
                    flip_y: false,
                    rotation: 0.,
                    center_x: 0.,
                    center_y: 0.,
                    matrix_auto_update: true,
                    repeat_y: b.scale[1],
                    offset_y: b.offset[1],
                },
            )]);
            let (_, sy, oy) = *conversion
                .converted
                .first()
                .ok_or("FBX texture compatibility plan refused")?;
            let idx = textures.len();
            textures.push(json!({"name":tx.name,"png":img.encoded,"wrap":wraps,"uv_matrix":[b.scale[0],0.,0.,0.,sy,0.,b.offset[0],oy,1.],"channel":b.uv_set,"video_index":tx.image.index(),"uv_name":null}));
            bindings.push(json!({"slot":slot,"texture":idx}));
        }
        materials.push(json!({"name":m.name,"observation":{"color":[base[0],base[1],base[2]],"emissive":emissive,"emissive_intensity":1.,"metalness":metal,"roughness":rough,"opacity":base[3],"normal_scale_x":m.gltf.as_ref().and_then(|v|v.normal_scale),"phong":phong,"shininess":shine,"specular_r":spec},"bindings":bindings}));
    }
    let bones = s
        .skins
        .iter()
        .flat_map(|x| x.joints.iter().copied())
        .collect::<HashSet<_>>();
    // glTF node array order is arbitrary. Normal FBX observation requires
    // parents before children; every parent, joint and animation target must
    // be remapped through the same stable identity table.
    let mut order = Vec::with_capacity(s.nodes.len());
    let mut mapping = vec![None; s.nodes.len()];
    while order.len() < s.nodes.len() {
        let before = order.len();
        for (i, node) in s.nodes.iter().enumerate() {
            if mapping[i].is_none() && node.parent.is_none_or(|p| mapping[p.index()].is_some()) {
                mapping[i] = Some(order.len());
                order.push(i);
            }
        }
        if before == order.len() {
            return Err("FBX invalid graph order".into());
        }
    }
    let mapping = mapping
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("FBX incomplete graph order")?;
    let raw = m2m_glb::parse_glb(glb).map_err(|e| e.to_string())?;
    let source_nodes = raw.json()["nodes"]
        .as_array()
        .ok_or("Missing source nodes")?;
    let mut worlds = vec![Affine64::IDENTITY; s.nodes.len()];
    let mut locals = vec![Affine64::IDENTITY; s.nodes.len()];
    for &i in &order {
        let n = &s.nodes[i];
        let original_world = verified
            .world(NodeId::new(i as u32))
            .ok_or("FBX world node")?;
        let local = export_local(source_nodes.get(i).ok_or("Missing source node")?, n.local)?;
        let world = n
            .parent
            .map(|p| worlds[p.index()])
            .unwrap_or(Affine64::IDENTITY)
            .compose(local);
        if world.max_abs_difference(original_world) > 1e-6 {
            return Err(format!(
                "FBX_UNSUPPORTED: normalized source world changes {}",
                n.name
            ));
        }
        worlds[i] = world;
        locals[i] = local;
    }
    let mut nodes = Vec::new();
    let mut corner_budget = 0usize;
    for i in order {
        let n = &s.nodes[i];
        let world = worlds[i];
        let local = locals[i];
        let mesh = if let Some(ins) = &n.instance {
            if ins.geometry_to_node != Affine64::IDENTITY {
                return Err("FBX_UNSUPPORTED: separate geometry attachment".into());
            }
            let mesh = &s.meshes[ins.mesh.index()];
            let weights = verified
                .morph_weights(NodeId::new(i as u32))
                .map_err(|e| e.to_string())?
                .map(|v| v.to_vec())
                .unwrap_or_else(|| vec![0.; mesh.morph_slots.len()]);
            if weights.len() != mesh.morph_slots.len()
                || weights.iter().any(|w| !(0. ..=1.).contains(w))
            {
                return Err("FBX_UNSUPPORTED: signed or extrapolated morph defaults".into());
            }
            let mut morphs = mesh
                .morph_slots
                .iter()
                .zip(&weights)
                .map(|(slot, &w)| {
                    let name = slot
                        .name
                        .as_ref()
                        .filter(|n| !n.is_empty())
                        .ok_or("FBX_UNSUPPORTED: unnamed morph target")?;
                    Ok((
                        name.clone(),
                        w,
                        Vec::<[f64; 3]>::new(),
                        None::<Vec<[f64; 3]>>,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let binding = ins.binding.map(|b| &s.bindings[b.index()]);
            let mut rows = Vec::new();
            let mut normal = Vec::new();
            let mut color = Vec::new();
            let mut tangents = Vec::new();
            let mut tangent_present = None;
            let mut color_name: Option<Option<String>> = None;
            let mut uv_rows: Vec<(u16, Vec<[f64; 2]>)> = Vec::new();
            let mut joints = Vec::new();
            let mut weights = Vec::new();
            let mut groups = Vec::new();
            let mut slots = Vec::new();
            let mut normal_present = None;
            for (pindex, pid) in mesh.primitives.iter().enumerate() {
                let p = &s.primitives[pid.index()];
                if p.morph_targets.len() != morphs.len() {
                    return Err("FBX_UNSUPPORTED: morph slot extent".into());
                }
                for (i, m) in p.morph_targets.iter().enumerate() {
                    if m.corner_tangent_deltas.is_some() {
                        return Err("FBX_UNSUPPORTED: morph tangent deltas".into());
                    }
                    if pindex == 0 && m.corner_normal_deltas.is_some() {
                        morphs[i].3 = Some(Vec::new());
                    }
                    if morphs[i].3.is_some() != m.corner_normal_deltas.is_some() {
                        return Err("FBX_UNSUPPORTED: mixed primitive morph normals".into());
                    }
                }
                let has_tangent = p.corner_tangents.is_some();
                if tangent_present.is_some_and(|last| last != has_tangent) {
                    return Err("FBX_UNSUPPORTED: mixed primitive tangent layouts".into());
                }
                tangent_present = Some(has_tangent);
                let source_color = match p.color_sets.as_slice() {
                    [] => None,
                    [c] if c.set == 0
                        && c.color_space == m2m_scene::ColorSpace::Linear
                        && c.corners.iter().all(|v| {
                            v[3] == 1. && v.iter().all(|n| n.is_finite() && (0. ..=1.).contains(n))
                        }) =>
                    {
                        Some(c)
                    }
                    _ => {
                        return Err(
                            "FBX_UNSUPPORTED: one opaque linear vertex color set required".into(),
                        )
                    }
                };
                let current_name = source_color.map(|c| c.name.clone());
                if color_name.as_ref().is_some_and(|old| *old != current_name) {
                    return Err("FBX_UNSUPPORTED: mixed vertex color layouts".into());
                }
                color_name = Some(current_name);
                let mat_index = p
                    .material
                    .ok_or("FBX_UNSUPPORTED: unassigned material")?
                    .index();
                let slot = slots.len();
                slots.push(mat_index);
                let present = p.corner_normals.is_some();
                if normal_present.is_some_and(|v| v != present) {
                    return Err("FBX_UNSUPPORTED: mixed normal layouts".into());
                }
                normal_present = Some(present);
                let sets = p.uv_sets.iter().map(|u| u.set).collect::<Vec<_>>();
                if pindex == 0 {
                    uv_rows = sets.iter().map(|&set| (set, Vec::new())).collect();
                }
                if sets != uv_rows.iter().map(|v| v.0).collect::<Vec<_>>()
                    || sets.iter().enumerate().any(|(i, &s)| s as usize != i)
                {
                    return Err("FBX_UNSUPPORTED: mixed/sparse UV layouts".into());
                }
                let influence = binding
                    .map(|b| {
                        b.influences
                            .iter()
                            .find(|r| r.primitive == *pid)
                            .ok_or("Missing source skin rows")
                    })
                    .transpose()?;
                let start = rows.len();
                for tri in &p.triangles {
                    for &c in tri {
                        let c = c as usize;
                        let point = p.corner_to_position[c] as usize;
                        rows.push(p.positions[point]);
                        for (out, target) in morphs.iter_mut().zip(&p.morph_targets) {
                            out.2.push(
                                target
                                    .position_deltas
                                    .as_ref()
                                    .map_or([0.; 3], |v| v[point]),
                            );
                            if let Some(normals) = &mut out.3 {
                                normals.push(
                                    target
                                        .corner_normal_deltas
                                        .as_ref()
                                        .ok_or("Morph normal extent")?[c],
                                );
                            }
                        }
                        if let Some(t) = &p.corner_tangents {
                            tangents.push(t[c]);
                        }
                        if let Some(cset) = source_color {
                            color.push(cset.corners[c]);
                        }
                        if let Some(n) = &p.corner_normals {
                            normal.push(n[c]);
                        }
                        for (out, uv) in uv_rows.iter_mut().zip(&p.uv_sets) {
                            out.1.push(uv.corners[c]);
                        }
                        if let Some(inf) = influence {
                            let row = &inf.rows[point];
                            if row.len() > 4 {
                                return Err(
                                    "FBX_UNSUPPORTED: more than four skin influences".into()
                                );
                            }
                            let mut a = [0u32; 4];
                            let mut b = [0f64; 4];
                            for (k, v) in row.iter().enumerate() {
                                a[k] = v.joint_slot;
                                b[k] = v.weight;
                            }
                            joints.push(a);
                            weights.push(b);
                        }
                    }
                }
                let count = rows.len() - start;
                corner_budget = corner_budget
                    .checked_add(count)
                    .filter(|n| *n <= 500_000)
                    .ok_or("FBX corner budget")?;
                groups.push(json!({"start":start,"count":count,"material":slot}));
            }
            let skin = if let Some(b) = binding {
                let skin = &s.skins[b.skin.index()];
                let palette = match &b.evidence {
                    BindEvidence::SkinInverseBindPalette => skin
                        .inverse_bind_palette
                        .as_ref()
                        .ok_or("Missing inverse bind palette")?
                        .clone(),
                    BindEvidence::ExplicitWorld {
                        mesh_bind_world,
                        joints,
                    } => {
                        if mesh_bind_world.max_abs_difference(world) > 1e-6 {
                            return Err("FBX bind world changed".into());
                        }
                        joints.iter().map(|j| j.geometry_to_bone).collect()
                    }
                };
                let inv = world.inverse().ok_or("Singular source mesh world")?;
                // The exact source palette is separate from the default node
                // pose. Never modify it to satisfy the legacy host snapshot
                // rule: normal native-glTF writer preserves the distinct bind.
                let inverses = palette
                    .iter()
                    .map(|p| mat(p.compose(inv)))
                    .collect::<Vec<_>>();
                json!({"joint_nodes":skin.joints.iter().map(|j|mapping[j.index()]).collect::<Vec<_>>(),"bind_matrix":mat(world),"bone_inverses":inverses,"skin_indices":joints,"skin_weights":weights})
            } else {
                Value::Null
            };
            let uvs=uv_rows.into_iter().map(|(i,values)|json!({"name":if i==0{"uv".to_string()}else{format!("uv{i}")},"source_name":null,"values":values})).collect::<Vec<_>>();
            let morphs=morphs.into_iter().map(|(name,default_weight,position_deltas,normal_deltas)|json!({"name":name,"default_weight":default_weight,"position_deltas":position_deltas,"normal_deltas":normal_deltas})).collect::<Vec<_>>();
            json!({"morphs":morphs,"positions":rows,"triangles":(0..rows.len()).collect::<Vec<_>>(),"normals":if normal_present==Some(true){json!(normal)}else{Value::Null},"uvs":uvs,"colors":color_name.flatten().map(|name|json!({"name":name,"values":color})),"tangents":if tangent_present==Some(true){json!(tangents)}else{Value::Null},"materials":slots,"groups":groups,"skin":skin})
        } else {
            Value::Null
        };
        nodes.push(json!({"name":n.name,"parent":n.parent.map(|p|mapping[p.index()]),"local":mat(local),"world":mat(world),"bone":bones.contains(&NodeId::new(i as u32)),"mesh":mesh}));
    }
    let mut clips = Vec::new();
    for c in &s.clips {
        let mut tracks = Vec::new();
        for ch in &c.channels {
            // An authored STEP channel with every value exactly identical
            // is also exactly LINEAR (including endpoints). Using the same
            // keys as a linear constant is a semantic identity, not baking or
            // approximating an actual step. Real varying STEP stays STEP.
            macro_rules! track {
                ($t:expr,$p:literal)=>{{
                    let t=$t;
                    let constant=t.keys.first().is_some_and(|first|t.keys.iter().all(|k|k.value==first.value));
                    let interp=match t.interpolation {
                        Interpolation::Linear=>"linear",
                        Interpolation::Step if constant=>"linear",
                        Interpolation::Step=>"step",
                        Interpolation::CubicSpline=>return Err("FBX_UNSUPPORTED: cubic spline animation".into())
                    };
                    json!({"node":mapping[ch.node.index()],"property":$p,"interpolation":interp,
                        "times":t.keys.iter().map(|k|k.time).collect::<Vec<_>>(),
                        "values":t.keys.iter().flat_map(|k|k.value).collect::<Vec<_>>()})
                }}
            }
            tracks.push(match &ch.values {
                ChannelValue::Translation(t) => track!(t, "position"),
                ChannelValue::Rotation(t) => track!(t, "quaternion"),
                ChannelValue::Scale(t) => track!(t, "scale"),
                ChannelValue::MorphWeights(t) => {
                    let interpolation=match t.interpolation {
                        Interpolation::Linear=>"linear",
                        Interpolation::Step=>"step",
                        Interpolation::CubicSpline=>return Err("FBX_UNSUPPORTED: cubic spline morph animation".into()),
                    };
                    json!({"node":mapping[ch.node.index()],"property":"weights","interpolation":interpolation,
                        "times":t.keys.iter().map(|k|k.time).collect::<Vec<_>>(),
                        "values":t.keys.iter().flat_map(|k|k.weights.iter().copied()).collect::<Vec<_>>()})
                }
            });
        }
        clips.push(json!({"name":c.name,"duration":c.duration,"tracks":tracks}));
    }
    let bytes=serde_json::to_vec(&json!({"schema":2,"preset":preset,"nodes":nodes,"materials":materials,"textures":textures,"clips":clips})).map_err(|e|e.to_string())?;
    m2m_fbx_transfer::normal_export_observation::encode_native_gltf_export(&bytes)
        .map_err(|e| format!("Native FBX export: {e:?}"))
}
