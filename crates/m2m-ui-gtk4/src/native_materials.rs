//! Preserve source material and UV identity through the expanded native
//! workbench geometry. The renderer receives actual per-primitive base-color
//! draws; full GLB export retains original glTF materials and encoded images.
use crate::import_scene::{fbx_world, reflected_affine, ImportedModel, SourceScene};
use m2m_scene::{ImageMime, MagFilter, MaterialModel, MinFilter, TextureRole, Wrap};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    decode_material_image, Material, MaterialPart, MaterialSampler, OpaqueLayer, SkinnedRig,
    TextureFilter, TextureWrap,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone)]
struct Part {
    start: usize,
    count: usize,
    index_count: usize,
    material: Option<usize>,
    preview: Material,
    preview_uv: Vec<[f32; 2]>,
    pbr_uv: [Vec<[f32; 2]>; 6],
    uvs: BTreeMap<u16, Vec<[f32; 2]>>,
    colors: Option<Vec<[f32; 4]>>,
    tangents: Option<Vec<[f32; 4]>>,
    morphs: Vec<crate::morph_surface::MorphRows>,
}
pub struct SurfacePlan {
    parts: Vec<Part>,
    materials: Value,
    textures: Value,
    samplers: Value,
    images: Vec<(Value, Vec<u8>)>,
    extensions: BTreeSet<String>,
    layered_preview_only: bool,
    direct_source_only: bool,
    morph_names: Vec<Option<String>>,
    morph_weights: Vec<f64>,
}
fn checked<const N: usize>(v: [f64; N]) -> Result<[f32; N], String> {
    let a = v.map(|v| v as f32);
    if a.iter().all(|v| v.is_finite()) {
        Ok(a)
    } else {
        Err("Material attribute outside Float32 range".into())
    }
}
/// Reorder every expanded corner attribute in lock-step with the static
/// geometry flattener. Retarget preserves authored source-binding row order.
fn reflected_fbx_nodes(
    geo: &m2m_fbx_transfer::StaticTransfer,
    binding: Option<usize>,
) -> Result<Vec<bool>, String> {
    if binding.is_some() {
        return Ok(vec![false; geo.nodes.len()]);
    }
    let world = fbx_world(geo)?;
    geo.nodes
        .iter()
        .zip(world)
        .map(|(node, w)| {
            if node.mesh.is_none() {
                return Ok(false);
            }
            let g = m2m_scene::Affine64(
                node.geometry_to_node
                    .ok_or("Missing source geometry attachment")?,
            );
            reflected_affine(w.compose(g))
        })
        .collect()
}
fn expanded_rows<const N: usize>(
    values: &[[f64; N]],
    reflected: bool,
) -> Result<Vec<[f32; N]>, String> {
    if !values.len().is_multiple_of(3) {
        return Err("Source attribute triangle extent".into());
    }
    let mut out = values
        .iter()
        .map(|&v| checked(v))
        .collect::<Result<Vec<_>, _>>()?;
    if reflected {
        for tri in out.as_chunks_mut::<3>().0 {
            tri.swap(1, 2);
        }
    }
    Ok(out)
}
fn static_fbx_tangents(
    geo: &m2m_fbx_transfer::StaticTransfer,
    worlds: &[m2m_scene::Affine64],
    node: usize,
    p: &m2m_fbx_transfer::TransferPrimitive,
    binding: Option<usize>,
    reflected: bool,
) -> Result<Option<Vec<[f32; 4]>>, String> {
    let Some(rows) = &p.tangents else {
        return Ok(None);
    };
    if binding.is_some() {
        // Ordinary skin vertices remain attachment-local; the qualified
        // palette transforms their normal/tangent together in the renderer.
        if reflected {
            return Err("Unexpected reflected skin tangent attachment".into());
        }
        return Ok(Some(expanded_rows(rows, false)?));
    }
    let n = &geo.nodes[node];
    let world = worlds[node].compose(m2m_scene::Affine64(
        n.geometry_to_node
            .ok_or("FBX tangent geometry attachment missing")?,
    ));
    let rows = rows
        .iter()
        .map(|&[x, y, z, w]| {
            let v = world.transform_vector([x, y, z]);
            let l = v.iter().map(|n| n * n).sum::<f64>().sqrt();
            if !l.is_finite() || l <= 1e-14 {
                return Err("Invalid transformed FBX tangent".into());
            }
            Ok([v[0] / l, v[1] / l, v[2] / l, if reflected { -w } else { w }])
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(expanded_rows(&rows, reflected)?))
}
fn neutral() -> Material {
    Material {
        opaque_layers: vec![],
        phong: None,
        base_color_factor: [1.; 4],
        base_color_texture: None,
        pbr: None,
        pbr_maps: [None, None, None, None, None, None],
        double_sided: false,
    }
}
fn sampler(a: Option<&m2m_scene::Sampler>) -> MaterialSampler {
    let Some(a) = a else {
        return MaterialSampler::default();
    };
    let wrap = |v| match v {
        Wrap::Clamp => TextureWrap::Clamp,
        Wrap::Repeat => TextureWrap::Repeat,
        Wrap::Mirror => TextureWrap::Mirror,
    };
    let mag = match a.mag {
        Some(MagFilter::Nearest) => TextureFilter::Nearest,
        _ => TextureFilter::Linear,
    };
    let (min, mip, use_mips) = match a.min {
        Some(MinFilter::Nearest) => (TextureFilter::Nearest, TextureFilter::Nearest, false),
        Some(MinFilter::Linear) => (TextureFilter::Linear, TextureFilter::Nearest, false),
        Some(MinFilter::NearestMipmapNearest) => {
            (TextureFilter::Nearest, TextureFilter::Nearest, true)
        }
        Some(MinFilter::LinearMipmapNearest) => {
            (TextureFilter::Linear, TextureFilter::Nearest, true)
        }
        Some(MinFilter::NearestMipmapLinear) => {
            (TextureFilter::Nearest, TextureFilter::Linear, true)
        }
        _ => (TextureFilter::Linear, TextureFilter::Linear, true),
    };
    MaterialSampler {
        wrap_u: wrap(a.wrap_u),
        wrap_v: wrap(a.wrap_v),
        mag,
        min,
        mip,
        use_mips,
    }
}
fn gltf_uv(
    uv: [f32; 2],
    offset: [f64; 2],
    scale: [f64; 2],
    rotation: f64,
) -> Result<[f32; 2], String> {
    let (sin, cos) = rotation.sin_cos();
    let x = f64::from(uv[0]) * scale[0];
    let y = f64::from(uv[1]) * scale[1];
    checked([offset[0] + cos * x - sin * y, offset[1] + sin * x + cos * y])
}
fn fbx_uv(
    uv: [f32; 2],
    offset: [f64; 2],
    repeat: [f64; 2],
    rotation: f64,
) -> Result<[f32; 2], String> {
    let (sin, cos) = rotation.sin_cos();
    let u = f64::from(uv[0]);
    let v = f64::from(uv[1]);
    checked([
        repeat[0] * (cos * u + sin * v) + offset[0],
        1. - (repeat[1] * (-sin * u + cos * v) + offset[1]),
    ])
}
impl SurfacePlan {
    fn new() -> Self {
        Self {
            parts: Vec::new(),
            materials: json!([]),
            textures: json!([]),
            samplers: json!([]),
            images: Vec::new(),
            extensions: BTreeSet::new(),
            layered_preview_only: false,
            direct_source_only: false,
            morph_names: vec![],
            morph_weights: vec![],
        }
    }
    fn from_gltf(
        model: &ImportedModel,
        scene: &m2m_scene::ValidatedScene,
        static_zero_morph: bool,
    ) -> Result<Self, String> {
        let mut plan = Self::new();
        let s = scene.scene();
        let data = crate::display_export::bounded(model.preview_path())?;
        let parsed = m2m_glb::parse_glb(&data).map_err(|e| e.to_string())?;
        let source = parsed.json();
        for key in [
            "KHR_materials_ior",
            "KHR_materials_specular",
            "KHR_materials_clearcoat",
            "KHR_texture_transform",
        ] {
            if source["extensionsUsed"]
                .as_array()
                .is_some_and(|x| x.iter().any(|v| v == key))
            {
                plan.extensions.insert(key.into());
            }
        }
        let raw_images = source["images"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if raw_images.len() != s.images.len() {
            return Err("Source image inventory mismatch".into());
        }
        for (raw, img) in raw_images.iter().zip(&s.images) {
            plan.images.push((raw.clone(), img.encoded.clone()));
        }
        for (key, out) in [
            ("materials", &mut plan.materials),
            ("textures", &mut plan.textures),
            ("samplers", &mut plan.samplers),
        ] {
            if let Some(v) = source.get(key) {
                *out = v.clone();
            }
        }
        let mut start = 0;
        for (node_index, node) in s.nodes.iter().enumerate() {
            let Some(ins) = &node.instance else { continue };
            let mesh = &s.meshes[ins.mesh.index()];
            if !mesh.morph_slots.is_empty() || ins.morph_weights.is_some() {
                let weights = ins
                    .morph_weights
                    .as_ref()
                    .or(mesh.default_morph_weights.as_ref());
                // Native Create fits the authored default and keeps scalar
                // shape animation on the new skin. Unrelated node motion
                // must never be dropped or reinterpreted as new bone motion.
                if static_zero_morph && weights.is_some_and(|v| v.iter().any(|w| *w != 0.)) {
                    return Err("Nonzero prop morph requires native dynamic deformation".into());
                }
                if !static_zero_morph {
                    if mesh.morph_slots.is_empty()
                        || ins.binding.is_some()
                        || s.nodes.iter().filter(|n| n.instance.is_some()).count() != 1
                    {
                        return Err(
                            "Native Create morph source requires one unskinned mesh instance"
                                .into(),
                        );
                    }
                    if s.clips.iter().any(|clip| {
                        clip.channels.iter().any(|c| {
                            c.node.index() != node_index
                                || !matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_))
                        })
                    }) {
                        return Err(
                            "Native Create animated morph source contains unsupported node motion"
                                .into(),
                        );
                    }
                }
                if !static_zero_morph {
                    plan.morph_names = mesh.morph_slots.iter().map(|m| m.name.clone()).collect();
                    plan.morph_weights = weights
                        .cloned()
                        .unwrap_or_else(|| vec![0.; mesh.morph_slots.len()]);
                }
            }
            for p in &mesh.primitives {
                let p = &s.primitives[p.index()];
                let world = scene
                    .geometry_world(m2m_scene::NodeId::new(node_index as u32))
                    .ok_or("Source geometric world missing")?;
                let reflected = reflected_affine(world)?;
                let mut c = p
                    .triangles
                    .iter()
                    .flat_map(|tri| {
                        let mut row = *tri;
                        if reflected {
                            row.swap(1, 2);
                        }
                        row.map(|v| v as usize)
                    })
                    .collect::<Vec<_>>();
                let index_count = c.len();
                c.extend(p.unreferenced_corners());
                let count = c.len();
                let mut uv = BTreeMap::new();
                for set in &p.uv_sets {
                    uv.insert(
                        set.set,
                        c.iter()
                            .map(|&i| checked(set.corners[i]))
                            .collect::<Result<Vec<_>, _>>()?,
                    );
                }
                let colors = p
                    .color_sets
                    .iter()
                    .find(|x| x.set == 0)
                    .map(|row| {
                        c.iter()
                            .map(|&i| checked(row.corners[i]))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?;
                let tangents = p
                    .corner_tangents
                    .as_ref()
                    .map(|values| {
                        c.iter()
                            .map(|&i| {
                                let [x, y, z, w] = values[i];
                                let v = world.transform_vector([x, y, z]);
                                let z = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                                if !z.is_finite() || z <= 1e-14 {
                                    return Err("Invalid transformed source tangent".into());
                                }
                                checked([
                                    v[0] / z,
                                    v[1] / z,
                                    v[2] / z,
                                    if reflected { -w } else { w },
                                ])
                            })
                            .collect::<Result<Vec<_>, String>>()
                    })
                    .transpose()?;
                if p.color_sets.iter().any(|x| x.set != 0) {
                    return Err("Native rigging material export supports COLOR_0; additional source colors need explicit support".into());
                }
                let mut preview = neutral();
                let mut preview_uv = vec![[0.; 2]; count];
                let mut pbr_uv: [Vec<[f32; 2]>; 6] = std::array::from_fn(|_| vec![[0.; 2]; count]);
                let mi = p.material.map(|m| m.index());
                if let Some(i) = mi {
                    let m = &s.materials[i];
                    preview.base_color_factor = checked(match m.model {
                        MaterialModel::Pbr { base, .. } => base,
                        MaterialModel::Phong { diffuse, .. } => diffuse,
                    })?;
                    preview.double_sided = m.double_sided;
                    if let MaterialModel::Pbr {
                        metallic,
                        roughness,
                        emissive,
                        ..
                    } = m.model
                    {
                        let source_specular_maps = [
                            m.textures
                                .iter()
                                .any(|b| b.role == TextureRole::SpecularStrength),
                            m.textures
                                .iter()
                                .any(|b| b.role == TextureRole::SpecularColor),
                        ];
                        preview.pbr =
                            Some(mesh2motion_rust_fork_desktop_wgpu_renderer::PbrMaterial {
                                dielectric_specular: mesh2motion_rust_fork_desktop_wgpu_renderer::PbrMaterial::dielectric_from_gltf(m.gltf.as_ref()).map_err(|e| e.to_string())?,
                                dielectric_source: if source_specular_maps.iter().any(|v|*v) {
                                    mesh2motion_rust_fork_desktop_wgpu_renderer::PbrMaterial::dielectric_source_from_gltf(m.gltf.as_ref()).map_err(|e|e.to_string())?
                                } else {[0.;4]},
                                source_specular_maps,
                                clearcoat: mesh2motion_rust_fork_desktop_wgpu_renderer::PbrMaterial::scalar_clearcoat_from_gltf(m.gltf.as_ref(), &m.textures).map_err(|e| e.to_string())?,
                                metallic: metallic as f32,
                                roughness: roughness as f32,
                                emissive: checked(emissive)?,
                                alpha: m.alpha,
                                unlit: source["materials"][i]["extensions"]
                                    .get("KHR_materials_unlit")
                                    .is_some(),
                                weight_heat_preview: false,
                                weight_index_preview: false,
                                normal_scale: m
                                    .gltf
                                    .as_ref()
                                    .and_then(|v| v.normal_scale)
                                    .unwrap_or(1.)
                                    as f32,
                                occlusion_strength: m
                                    .gltf
                                    .as_ref()
                                    .and_then(|v| v.occlusion_strength)
                                    .unwrap_or(1.)
                                    as f32,
                            });
                    }
                    for (slot, role) in [
                        TextureRole::MetallicRoughness,
                        TextureRole::Normal,
                        TextureRole::Occlusion,
                        TextureRole::Emissive,
                        TextureRole::SpecularStrength,
                        TextureRole::SpecularColor,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if let Some(b) = m.textures.iter().find(|b| b.role == role) {
                            let tx = &s.textures[b.texture.index()];
                            let img = &s.images[tx.image.index()];
                            let mime = match img.mime {
                                ImageMime::Png => "image/png",
                                ImageMime::Jpeg => "image/jpeg",
                            };
                            preview.pbr_maps[slot] = Some(
                                crate::retarget::desktop_preview_texture(
                                    mime,
                                    &img.encoded,
                                    sampler(tx.sampler.map(|i| &s.samplers[i.index()])),
                                    matches!(
                                        role,
                                        TextureRole::Emissive | TextureRole::SpecularColor
                                    ),
                                )
                                .map_err(|e| e.to_string())?,
                            );
                            pbr_uv[slot] = uv
                                .get(&b.uv_set)
                                .ok_or("Missing source PBR UV set")?
                                .iter()
                                .map(|&v| gltf_uv(v, b.offset, b.scale, b.rotation))
                                .collect::<Result<_, _>>()?;
                        }
                    }
                    if let Some(b) = m.textures.iter().find(|b| b.role == TextureRole::BaseColor) {
                        let tx = &s.textures[b.texture.index()];
                        let img = &s.images[tx.image.index()];
                        let mime = match img.mime {
                            ImageMime::Png => "image/png",
                            ImageMime::Jpeg => "image/jpeg",
                        };
                        preview.base_color_texture = Some(
                            crate::retarget::desktop_preview_texture(
                                mime,
                                &img.encoded,
                                sampler(tx.sampler.map(|i| &s.samplers[i.index()])),
                                true,
                            )
                            .map_err(|e| e.to_string())?,
                        );
                        let src = uv
                            .get(&b.uv_set)
                            .ok_or("Missing source base-color UV set")?;
                        preview_uv = src
                            .iter()
                            .map(|&v| gltf_uv(v, b.offset, b.scale, b.rotation))
                            .collect::<Result<_, _>>()?;
                    }
                }
                let morphs = p
                    .morph_targets
                    .iter()
                    .filter(|_| !static_zero_morph)
                    .map(|m| {
                        let pos = m.position_deltas.as_ref().map(|v| {
                            c.iter()
                                .map(|&i| v[p.corner_to_position[i] as usize])
                                .collect::<Vec<_>>()
                        });
                        let normals = m
                            .corner_normal_deltas
                            .as_ref()
                            .map(|v| c.iter().map(|&i| v[i]).collect::<Vec<_>>());
                        let tangent = m
                            .corner_tangent_deltas
                            .as_ref()
                            .map(|v| c.iter().map(|&i| v[i]).collect::<Vec<_>>());
                        let base_n = p
                            .corner_normals
                            .as_ref()
                            .map(|v| c.iter().map(|&i| v[i]).collect::<Vec<_>>());
                        let base_t = p
                            .corner_tangents
                            .as_ref()
                            .map(|v| c.iter().map(|&i| v[i]).collect::<Vec<_>>());
                        crate::morph_surface::project_delta_rows(
                            world,
                            base_n.as_deref(),
                            base_t.as_deref(),
                            pos.as_deref(),
                            normals.as_deref(),
                            tangent.as_deref(),
                            count,
                        )
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                plan.parts.push(Part {
                    start,
                    count,
                    index_count,
                    material: mi,
                    preview,
                    preview_uv,
                    pbr_uv,
                    uvs: uv,
                    colors,
                    tangents,
                    morphs,
                });
                start += count;
            }
        }
        Ok(plan)
    }
    fn from_phong(
        f: &m2m_fbx_transfer::phong_scene_transfer::PhongSceneTransfer,
        binding: Option<usize>,
    ) -> Result<Self, String> {
        let mut plan = Self::new();
        let material = &f.material;
        for img in &material.images {
            plan.images.push((
                json!({"name":img.name,"mimeType":img.mime}),
                img.encoded.clone(),
            ));
        }
        let wrap = |v: &str| match v {
            "repeat" => Ok((10497, TextureWrap::Repeat)),
            "clamp" => Ok((33071, TextureWrap::Clamp)),
            "mirror" => Ok((33648, TextureWrap::Mirror)),
            _ => Err("Unknown source Phong wrap"),
        };
        let filter = |v: &str| match v {
            "nearest" => Ok((9728, TextureFilter::Nearest)),
            "linear" => Ok((9729, TextureFilter::Linear)),
            _ => Err("Unknown source Phong filter"),
        };
        let mut sampling = Vec::new();
        for a in &material.samplers {
            let (wrap_s, u) = wrap(a.wrap_u)?;
            let (wrap_t, v) = wrap(a.wrap_v)?;
            let (mag_code, mag) = filter(a.mag.unwrap_or("linear"))?;
            let (min_code, min, mip, use_mips) = match a.min.unwrap_or("linear_mipmap_linear") {
                "nearest" => (9728, TextureFilter::Nearest, TextureFilter::Nearest, false),
                "linear" => (9729, TextureFilter::Linear, TextureFilter::Nearest, false),
                "nearest_mipmap_nearest" => {
                    (9984, TextureFilter::Nearest, TextureFilter::Nearest, true)
                }
                "linear_mipmap_nearest" => {
                    (9985, TextureFilter::Linear, TextureFilter::Nearest, true)
                }
                "nearest_mipmap_linear" => {
                    (9986, TextureFilter::Nearest, TextureFilter::Linear, true)
                }
                "linear_mipmap_linear" => {
                    (9987, TextureFilter::Linear, TextureFilter::Linear, true)
                }
                _ => return Err("Unknown source Phong min filter".into()),
            };
            sampling.push(MaterialSampler {
                wrap_u: u,
                wrap_v: v,
                mag,
                min,
                mip,
                use_mips,
            });
            plan.samplers.as_array_mut().unwrap().push(
                json!({"wrapS":wrap_s,"wrapT":wrap_t,"magFilter":mag_code,"minFilter":min_code}),
            );
        }
        for tx in &material.textures {
            let mut value = json!({"name":tx.name,"source":tx.image});
            if let Some(i) = tx.sampler {
                value["sampler"] = json!(i);
            }
            plan.textures.as_array_mut().unwrap().push(value);
        }
        let mut preview_materials = Vec::new();
        for m in &material.materials {
            let mut preview = Material {
                opaque_layers: vec![],
                phong: Some(mesh2motion_rust_fork_desktop_wgpu_renderer::PhongMaterial {
                    lambert: false,
                    specular: checked(m.specular)?,
                    shininess: checked([m.shininess])?[0],
                    emissive: checked(m.emissive)?,
                    bump_scale: 0.,
                }),
                base_color_factor: checked(m.diffuse)?,
                base_color_texture: None,
                pbr: None,
                pbr_maps: [None, None, None, None, None, None],
                double_sided: m.double_sided,
            };
            let mut mat = json!({"name":m.name,"doubleSided":m.double_sided,"alphaMode":if m.diffuse[3]<1.{"BLEND"}else{"OPAQUE"},"pbrMetallicRoughness":{"baseColorFactor":m.diffuse,"metallicFactor":0.,"roughnessFactor":(1.-m.shininess.max(0.).sqrt()/10.).clamp(0.,1.)},"emissiveFactor":m.emissive});
            if m.specular.iter().all(|v| *v >= 0.) {
                plan.extensions.insert("KHR_materials_specular".into());
                mat["extensions"] =
                    json!({"KHR_materials_specular":{"specularColorFactor":m.specular}});
            }
            let mut base_uv = None;
            for b in &m.bindings {
                if b.role != "base_color"
                    || b.rotation != 0.
                    || b.offset != [0.; 2]
                    || b.scale != [1.; 2]
                {
                    return Err("Unknown known-Phong texture binding".into());
                }
                let tx = &material.textures[b.texture];
                let img = &material.images[tx.image];
                preview.base_color_texture = Some(
                    decode_material_image(
                        img.mime,
                        &img.encoded,
                        tx.sampler.map(|i| sampling[i]).unwrap_or_default(),
                    )
                    .map_err(|e| e.to_string())?,
                );
                base_uv = Some(b.uv_set);
                plan.extensions.insert("KHR_texture_transform".into());
                mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":b.texture,"texCoord":b.uv_set,"extensions":{"KHR_texture_transform":{"offset":[0.,1.],"scale":[1.,-1.]}}});
            }
            preview_materials.push((preview, base_uv));
            plan.materials.as_array_mut().unwrap().push(mat);
        }
        let mut start = 0;
        let reflected = reflected_fbx_nodes(&f.geometry, binding)?;
        let worlds = if f
            .geometry
            .meshes
            .iter()
            .flat_map(|m| &m.primitives)
            .any(|p| p.tangents.is_some())
        {
            fbx_world(&f.geometry)?
        } else {
            vec![]
        };
        for (ni, node) in f.geometry.nodes.iter().enumerate() {
            if binding.is_some_and(|id| id != ni) {
                continue;
            }
            let Some(mi) = node.mesh else { continue };
            for (pi, p) in f.geometry.meshes[mi].primitives.iter().enumerate() {
                let count = p.positions.len();
                let mut uv = BTreeMap::new();
                for set in &p.uvs {
                    uv.insert(set.set, expanded_rows(&set.values, reflected[ni])?);
                }
                let material = f.mesh_materials[mi][pi];
                let (preview, base_uv) = material
                    .map(|i| preview_materials[i].clone())
                    .unwrap_or((neutral(), None));
                let preview_uv = if let Some(i) = base_uv {
                    uv.get(&i)
                        .ok_or("Missing source Phong UV")?
                        .iter()
                        .map(|&v| fbx_uv(v, [0.; 2], [1.; 2], 0.))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    vec![[0.; 2]; count]
                };
                plan.parts.push(Part {
                    start,
                    count,
                    index_count: count,
                    material,
                    preview,
                    preview_uv,
                    pbr_uv: std::array::from_fn(|_| vec![[0.; 2]; count]),
                    uvs: uv,
                    colors: p
                        .colors
                        .as_ref()
                        .map(|rows| expanded_rows(rows, reflected[ni]))
                        .transpose()?,
                    tangents: static_fbx_tangents(
                        &f.geometry,
                        &worlds,
                        ni,
                        p,
                        binding,
                        reflected[ni],
                    )?,
                    morphs: vec![],
                });
                start += count;
            }
        }
        Ok(plan)
    }
    /// Native per-fragment playback of the already-qualified opaque FBX
    /// layer plan; source images and UV sets remain independent. Export
    /// cannot yet express this graph in glTF and is explicitly refused.
    fn from_layered_fbx(
        geo: &m2m_fbx_transfer::StaticTransfer,
        legacy: &m2m_fbx_transfer::generic_skin_scene::LegacySkinMaterials,
        binding: Option<usize>,
    ) -> Result<Self, String> {
        let layered = legacy
            .layered_resources
            .as_ref()
            .ok_or("Missing layered FBX source plan")?;
        let mut plan = Self::new();
        plan.layered_preview_only = true;
        let mut draw_map = BTreeMap::new();
        for draw in &layered.draws {
            if draw_map.insert((draw.mesh, draw.material), draw).is_some() {
                return Err("Ambiguous layered FBX draw".into());
            }
        }
        let wrap = |v| match v {
            0 => Ok(TextureWrap::Repeat),
            1 => Ok(TextureWrap::Clamp),
            _ => Err("Unsupported layered wrap"),
        };
        let mut start = 0usize;
        let reflected = reflected_fbx_nodes(geo, binding)?;
        for (ni, node) in geo.nodes.iter().enumerate() {
            if binding.is_some_and(|id| id != ni) {
                continue;
            }
            let Some(mi) = node.mesh else { continue };
            for (pi, p) in geo.meshes[mi].primitives.iter().enumerate() {
                let count = p.positions.len();
                if p.tangents.is_some() {
                    return Err("Unsupported layered FBX authored tangent frame".into());
                }
                if p.colors.is_some() {
                    return Err("Unsupported layered FBX vertex colors".into());
                }
                let mut uvs = BTreeMap::new();
                for set in &p.uvs {
                    uvs.insert(set.set, expanded_rows(&set.values, reflected[ni])?);
                }
                let material = legacy
                    .mesh_materials
                    .get(mi)
                    .and_then(|r| r.get(pi))
                    .copied()
                    .flatten();
                let mut preview = neutral();
                let mut preview_uv = vec![[0.; 2]; count];
                let mut pbr_uv = std::array::from_fn(|_| vec![[0.; 2]; count]);
                let mut last_layer_uv = None;
                if let Some(material) = material {
                    let m = legacy
                        .materials
                        .get(material)
                        .ok_or("Missing layered source material")?;
                    if m.opacity != 1. {
                        return Err(
                            "Native layered preview requires opaque material coverage".into()
                        );
                    }
                    preview.base_color_factor =
                        checked([m.color[0], m.color[1], m.color[2], m.opacity])?;
                    preview.phong =
                        Some(mesh2motion_rust_fork_desktop_wgpu_renderer::PhongMaterial {
                            lambert: m.lambert,
                            specular: checked(m.specular)?,
                            shininess: checked([m.shininess])?[0],
                            emissive: [0.; 3],
                            bump_scale: checked([m.bump_scale])?[0],
                        });
                    preview.double_sided = true;
                    if let Some(draw) = draw_map.get(&(mi, material)) {
                        if draw.layers.is_empty()
                            || draw.layers.len() > 8
                            || draw.layers[0].opacity != 1.
                            || !matches!(draw.layers[0].mode, 0 | 4)
                        {
                            return Err("Native layered preview requires an opaque bottom and up to seven additional layers".into());
                        }
                        if draw.layers[0].coverage_from_texture {
                            return Err("Native layered base image must be opaque".into());
                        }
                        for (i, l) in draw.layers.iter().enumerate() {
                            let image = layered
                                .images
                                .get(l.image)
                                .ok_or("Missing source layered image")?;
                            let sampler = MaterialSampler {
                                wrap_u: wrap(l.wrap[0])?,
                                wrap_v: wrap(l.wrap[1])?,
                                mag: TextureFilter::Linear,
                                min: TextureFilter::Linear,
                                mip: TextureFilter::Nearest,
                                use_mips: false,
                            };
                            let texture = decode_material_image(image.mime, &image.bytes, sampler)
                                .map_err(|e| e.to_string())?;
                            let uv_index =
                                u16::try_from(l.uv_index).map_err(|_| "Layer UV range")?;
                            if !p
                                .uvs
                                .iter()
                                .any(|set| set.set == uv_index && set.name == l.uv_name)
                            {
                                return Err("Layered source UV identity differs".into());
                            }
                            let rows = uvs
                                .get(&uv_index)
                                .ok_or("Missing source layer UV")?
                                .iter()
                                .map(|v| {
                                    let [a, b, _, c, d, _, x, y, _] = l.uv_matrix;
                                    let (u, v) = (f64::from(v[0]), f64::from(v[1]));
                                    checked([a * u + c * v + x, 1. - (b * u + d * v + y)])
                                })
                                .collect::<Result<Vec<_>, _>>()?;
                            if i == 0 {
                                preview.base_color_texture = Some(texture);
                                preview_uv = rows;
                            } else {
                                if i == 7 {
                                    // Layered inputs have no PBR/tangent lane. Preserve the final
                                    // sample coordinate without adding a vertex attribute.
                                    last_layer_uv = Some(
                                        rows.into_iter().map(|[u, v]| [u, v, 0., 0.]).collect(),
                                    );
                                } else {
                                    pbr_uv[i - 1] = rows;
                                }
                                // Bounded varying-alpha subset: coverage layers
                                // need the plan-level straight-alpha proof and
                                // source-over modes {0,4}; opaque layers keep
                                // the exact existing path (coverage: false).
                                let coverage = l.coverage_from_texture;
                                if coverage {
                                    let proven = draw.varying_alpha_qualified
                                        && matches!(l.mode, 0 | 4)
                                        && layered.varying_alpha.as_ref().is_some_and(|va| {
                                            va.proofs.iter().any(|p| {
                                                p.image == l.image
                                                    && p.sha256 == image.sha256
                                                    && p.source_id == image.video_source_id
                                                    && p.dimensions == image.dimensions
                                                    && p.straight_alpha_attested
                                            })
                                        });
                                    if !proven {
                                        return Err(
                                            "Native layered coverage requires proven straight alpha"
                                                .into(),
                                        );
                                    }
                                }
                                preview.opaque_layers.push(OpaqueLayer {
                                    mode: l.mode,
                                    opacity: l.opacity as f32,
                                    texture,
                                    coverage,
                                });
                            }
                        }
                    } else if draw_map.keys().any(|&(_, m)| m == material) {
                        return Err("Missing layered source material draw for mesh".into());
                    }
                }
                plan.parts.push(Part {
                    start,
                    count,
                    index_count: count,
                    material,
                    preview,
                    preview_uv,
                    pbr_uv,
                    uvs,
                    colors: None,
                    tangents: last_layer_uv,
                    morphs: vec![],
                });
                start = start
                    .checked_add(count)
                    .ok_or("Layered vertex range overflow")?;
            }
        }
        if plan.parts.is_empty() {
            return Err("No layered native draw".into());
        }
        Ok(plan)
    }
    fn from_fbx(model: &ImportedModel, binding: Option<usize>) -> Result<Self, String> {
        use m2m_fbx_transfer::editor_route::EditorFbxScene;
        let SourceScene::Fbx(fbx) = &model.source else {
            return Err("Expected FBX source".into());
        };
        let geo = fbx.geometry();
        let legacy = match fbx {
            EditorFbxScene::GenericStatic(v) => Some(&v.legacy_materials),
            EditorFbxScene::Skin(v) => v.legacy_materials.as_ref(),
            EditorFbxScene::Static(_) => None,
            EditorFbxScene::Phong(v) => return Self::from_phong(v, binding),
            _ => return Err("No FBX mesh material source".into()),
        };
        let mut plan = Self::new();
        if let Some(l) = legacy.filter(|l| l.layered_resources.is_some()) {
            return Self::from_layered_fbx(geo, l, binding);
        }
        if geo.meshes.iter().any(|m| !m.morph_slots.is_empty()) {
            let [mesh] = geo.meshes.as_slice() else {
                return Err("Native FBX morph source requires one mesh".into());
            };
            if geo.nodes.iter().filter(|n| n.mesh.is_some()).count() != 1 {
                return Err("Native FBX constant morph source requires single instance".into());
            }
            plan.morph_names = mesh.morph_slots.clone();
            plan.morph_weights = mesh
                .default_morph_weights
                .clone()
                .unwrap_or_else(|| vec![0.; plan.morph_names.len()]);
        }
        // A rotated, non-uniform FBX sampling matrix cannot generally be
        // encoded by glTF's KHR_texture_transform (its scale/rotation order
        // differs). Materialize the exact affine sample coordinates as
        // additional UV streams, retaining every original authored stream.
        // Deduplicate by actual source texture and UV set; use identical
        // layouts across all primitives so subsequent FBX export can preserve
        // them. No image flattening or guessed missing UV values.
        let mut rotated_uvs = BTreeMap::<(u16, usize), u16>::new();
        if let Some((l, res)) = legacy.and_then(|l| l.texture_resources.as_ref().map(|r| (l, r))) {
            let max_set = geo
                .meshes
                .iter()
                .flat_map(|m| &m.primitives)
                .flat_map(|p| &p.uvs)
                .map(|uv| uv.set)
                .max();
            for v in &l.texture_views {
                let tx = res
                    .textures
                    .get(v.texture)
                    .ok_or("Missing source texture view")?;
                if tx.rotation == 0. {
                    continue;
                }
                let next = usize::from(max_set.unwrap_or(0))
                    + usize::from(max_set.is_some())
                    + rotated_uvs.len();
                if let std::collections::btree_map::Entry::Vacant(slot) =
                    rotated_uvs.entry((v.uv_set, v.texture))
                {
                    if next >= 4 {
                        return Err("FBX rotated texture exceeds four qualified UV streams".into());
                    }
                    slot.insert(next as u16);
                }
            }
        }
        if let Some(l) = legacy {
            if let Some(res) = &l.texture_resources {
                for im in &res.images {
                    plan.images.push((json!({"mimeType":im.mime,"name":format!("FBX image {}",im.video_source_id)}),im.bytes.clone()));
                }
                for tx in &res.textures {
                    let wrap = |v| match v {
                        0 => Ok(10497),
                        1 => Ok(33071),
                        _ => Err("Unsupported FBX texture wrap"),
                    };
                    let id = plan.samplers.as_array().unwrap().len();
                    plan.samplers.as_array_mut().unwrap().push(json!({"wrapS":wrap(tx.wrap[0])?,"wrapT":wrap(tx.wrap[1])?,"magFilter":9729,"minFilter":9987}));
                    plan.textures
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":tx.name,"source":tx.image,"sampler":id}));
                }
            }
            for (mi, m) in l.materials.iter().enumerate() {
                let rough = if m.lambert {
                    1.
                } else {
                    (1. - m.shininess.max(0.).sqrt() / 10.).clamp(0., 1.)
                };
                let metallic = if m.lambert {
                    0.
                } else {
                    m.reflectivity.clamp(0., 1.)
                };
                let mut mat = json!({"name":m.name,"doubleSided":true,"alphaMode":if m.opacity<1.{"BLEND"}else{"OPAQUE"},"pbrMetallicRoughness":{"baseColorFactor":[m.color[0],m.color[1],m.color[2],m.opacity],"metallicFactor":metallic,"roughnessFactor":rough}});
                if m.lambert {
                    plan.extensions.insert("KHR_materials_specular".into());
                    mat["extensions"]["KHR_materials_specular"]["specularFactor"] = json!(0.);
                }
                for v in l.texture_views.iter().filter(|v| v.material == mi) {
                    let tx = &l
                        .texture_resources
                        .as_ref()
                        .ok_or("Missing FBX direct texture resources")?
                        .textures[v.texture];
                    let info = if let Some(&derived) = rotated_uvs.get(&(v.uv_set, v.texture)) {
                        // UV stream already contains the full FBX sample affine in glTF image coordinates.
                        json!({"index":v.texture,"texCoord":derived})
                    } else {
                        plan.extensions.insert("KHR_texture_transform".into());
                        // FBX UV is bottom-origin, glTF image coordinates top-origin.
                        json!({"index":v.texture,"texCoord":v.uv_set,"extensions":{"KHR_texture_transform":{"offset":[tx.offset[0],1.-tx.offset[1]],"scale":[tx.repeat[0],-tx.repeat[1]]}}})
                    };
                    match v.slot {
                        "map" => mat["pbrMetallicRoughness"]["baseColorTexture"] = info,
                        // These source Phong roles are evaluated by the native
                        // shader; no glTF image approximation can retain them
                        // with independent UVs. Exact source FBX remains.
                        "bumpMap" | "alphaMap" | "displacementMap" => {
                            plan.direct_source_only = true;
                        }
                        "normalMap" => mat["normalTexture"] = info,
                        "aoMap" => mat["occlusionTexture"] = info,
                        "emissiveMap" => {
                            mat["emissiveTexture"] = info;
                            mat["emissiveFactor"] = json!([1., 1., 1.]);
                        }
                        "specularMap" if m.lambert => {
                            // Source Lambert uses this map only with environment
                            // reflection (not admitted); retain exact FBX graph.
                            plan.direct_source_only = true;
                        }
                        "specularMap" => {
                            plan.extensions.insert("KHR_materials_specular".into());
                            mat["extensions"]["KHR_materials_specular"]["specularColorTexture"] =
                                info;
                        }
                        _ => {
                            return Err(format!(
                                "Native FBX material conversion unsupported slot {}",
                                v.slot
                            ));
                        }
                    }
                }
                plan.materials.as_array_mut().unwrap().push(mat);
            }
        }
        let mut start = 0;
        let reflected = reflected_fbx_nodes(geo, binding)?;
        let worlds = if geo
            .meshes
            .iter()
            .flat_map(|m| &m.primitives)
            .any(|p| p.tangents.is_some() || !p.morph_targets.is_empty())
        {
            fbx_world(geo)?
        } else {
            vec![]
        };
        for (node_id, node) in geo.nodes.iter().enumerate() {
            if binding.is_some_and(|i| i != node_id) {
                continue;
            }
            let Some(mesh_idx) = node.mesh else { continue };
            let mesh = &geo.meshes[mesh_idx];
            for (pi, p) in mesh.primitives.iter().enumerate() {
                let count = p.positions.len();
                let mut uv = BTreeMap::new();
                for set in &p.uvs {
                    uv.insert(set.set, expanded_rows(&set.values, reflected[node_id])?);
                }
                if !rotated_uvs.is_empty() {
                    let resources = legacy
                        .and_then(|l| l.texture_resources.as_ref())
                        .ok_or("Missing rotated texture resources")?;
                    for (&(source, texture), &derived) in &rotated_uvs {
                        let tx = &resources.textures[texture];
                        let rows = uv
                            .get(&source)
                            .ok_or("FBX rotated texture requires common authored UV layout")?
                            .iter()
                            .map(|&v| fbx_uv(v, tx.offset, tx.repeat, tx.rotation))
                            .collect::<Result<Vec<_>, _>>()?;
                        if uv.insert(derived, rows).is_some() {
                            return Err("Derived FBX UV collision".into());
                        }
                    }
                    if uv.keys().copied().enumerate().any(|(i, k)| i != k as usize) {
                        return Err("FBX rotated texture requires consecutive UV layout".into());
                    }
                }
                let mi = legacy
                    .and_then(|m| m.mesh_materials.get(mesh_idx))
                    .and_then(|r| r.get(pi))
                    .copied()
                    .flatten();
                let mut preview = neutral();
                let mut preview_uv = vec![[0.; 2]; count];
                let mut pbr_uv = std::array::from_fn(|_| vec![[0.; 2]; count]);
                if let (Some(mi), Some(l)) = (mi, legacy) {
                    let m = &l.materials[mi];
                    preview.base_color_factor =
                        checked([m.color[0], m.color[1], m.color[2], m.opacity])?;
                    preview.phong =
                        Some(mesh2motion_rust_fork_desktop_wgpu_renderer::PhongMaterial {
                            lambert: m.lambert,
                            specular: checked(m.specular)?,
                            shininess: checked([m.shininess])?[0],
                            emissive: [0.; 3],
                            bump_scale: checked([m.bump_scale])?[0],
                        });
                    preview.double_sided = true;
                    for v in l.texture_views.iter().filter(|v| v.material == mi) {
                        let res = l
                            .texture_resources
                            .as_ref()
                            .ok_or("FBX texture resources missing")?;
                        let tx = res
                            .textures
                            .get(v.texture)
                            .ok_or("FBX texture identity missing")?;
                        let img = res
                            .images
                            .get(tx.image)
                            .ok_or("FBX image identity missing")?;
                        let wrap = |v| match v {
                            0 => Ok(TextureWrap::Repeat),
                            1 => Ok(TextureWrap::Clamp),
                            _ => Err("Unsupported FBX texture wrap"),
                        };
                        let sampler = MaterialSampler {
                            wrap_u: wrap(tx.wrap[0])?,
                            wrap_v: wrap(tx.wrap[1])?,
                            ..Default::default()
                        };
                        let texture = decode_material_image(img.mime, &img.bytes, sampler)
                            .map_err(|e| e.to_string())?;
                        let src = uv.get(&v.uv_set).ok_or("FBX role UV missing")?;
                        let role_uv = src
                            .iter()
                            .map(|&u| fbx_uv(u, tx.offset, tx.repeat, tx.rotation))
                            .collect::<Result<Vec<_>, _>>()?;
                        match v.slot {
                            "map" if v.srgb => {
                                preview.base_color_texture = Some(texture);
                                preview_uv = role_uv;
                            }
                            "bumpMap" if !v.srgb => {
                                preview.pbr_maps[0] = Some(texture);
                                pbr_uv[0] = role_uv;
                            }
                            "alphaMap" if !v.srgb => {
                                preview.pbr_maps[3] = Some(texture);
                                pbr_uv[3] = role_uv;
                            }
                            "displacementMap" if !v.srgb => {
                                preview.pbr_maps[4] = Some(texture);
                                pbr_uv[4] = role_uv;
                            }
                            "normalMap" if !v.srgb => {
                                preview.pbr_maps[1] = Some(texture);
                                pbr_uv[1] = role_uv;
                            }
                            "aoMap" if !v.srgb => {
                                preview.pbr_maps[2] = Some(texture);
                                pbr_uv[2] = role_uv;
                            }
                            "specularMap" if v.srgb => {
                                preview.pbr_maps[5] = Some(texture);
                                pbr_uv[5] = role_uv;
                            }
                            _ => {
                                return Err(format!(
                                    "Native FBX preview unsupported source texture role/color space {}",
                                    v.slot
                                ));
                            }
                        }
                    }
                }
                let mut morphs = Vec::new();
                if !p.morph_targets.is_empty() {
                    let node = &geo.nodes[node_id];
                    let world = if binding.is_some() {
                        m2m_scene::Affine64::IDENTITY
                    } else {
                        worlds
                            .get(node_id)
                            .ok_or("FBX morph source world missing")?
                            .compose(m2m_scene::Affine64(
                                node.geometry_to_node
                                    .ok_or("FBX morph attachment missing")?,
                            ))
                    };
                    for target in &p.morph_targets {
                        let mut rows = crate::morph_surface::project_delta_rows(
                            world,
                            p.normals.as_deref(),
                            p.tangents.as_deref(),
                            target.positions.as_deref(),
                            target.normals.as_deref(),
                            target.tangents.as_deref(),
                            count,
                        )?;
                        if reflected[node_id] {
                            for rows in [&mut rows.positions, &mut rows.normals, &mut rows.tangents]
                                .into_iter()
                                .flatten()
                            {
                                for tri in rows.as_chunks_mut::<3>().0 {
                                    tri.swap(1, 2);
                                }
                            }
                        }
                        morphs.push(rows);
                    }
                }
                plan.parts.push(Part {
                    start,
                    count,
                    index_count: count,
                    material: mi,
                    preview,
                    preview_uv,
                    pbr_uv,
                    uvs: uv,
                    colors: p
                        .colors
                        .as_ref()
                        .map(|rows| expanded_rows(rows, reflected[node_id]))
                        .transpose()?,
                    tangents: static_fbx_tangents(
                        geo,
                        &worlds,
                        node_id,
                        p,
                        binding,
                        reflected[node_id],
                    )?,
                    morphs,
                });
                start += count;
            }
        }
        Ok(plan)
    }
    pub fn from_model(model: &ImportedModel, binding: Option<usize>) -> Result<Self, String> {
        match &model.source {
            SourceScene::Glb(scene) => Self::from_gltf(model, scene, false),
            SourceScene::Fbx(_) => Self::from_fbx(model, binding),
        }
    }
    /// Exact material bridge for the explicit nonordinary FBX GPU route.
    /// The immutable canonical primitive IDs and attachment drive the draw;
    /// only the already-qualified legacy display material and corner UV rows
    /// are transferred from the editor projection.
    pub fn nonordinary_surfaces(
        model: &ImportedModel,
    ) -> Result<Vec<mesh2motion_rust_fork_desktop_wgpu_renderer::NonordinarySurface>, String> {
        use m2m_fbx_transfer::editor_route::EditorFbxScene;
        use m2m_scene::NodeId;
        use mesh2motion_rust_fork_desktop_wgpu_renderer::NonordinarySurface;
        let auth = model
            .nonordinary_fbx()
            .ok_or("Missing authenticated nonordinary FBX")?;
        let SourceScene::Fbx(EditorFbxScene::Skin(skin)) = &model.source else {
            return Err("Missing nonordinary source skin projection".into());
        };
        let attachment = auth.attachment();
        let node =
            NodeId::new(u32::try_from(attachment.node).map_err(|_| "Attachment node range")?);
        let canonical = auth.canonical_scene().scene();
        let instance = canonical
            .nodes
            .get(node.index())
            .and_then(|n| n.instance.as_ref())
            .ok_or("Authenticated attachment has no canonical instance")?;
        if instance.mesh.index() != attachment.mesh || instance.binding.is_none() {
            return Err("Authenticated attachment mismatch".into());
        }
        let mesh = canonical
            .meshes
            .get(attachment.mesh)
            .ok_or("Canonical mesh missing")?;
        let ids = skin
            .mesh_primitive_ids
            .get(attachment.mesh)
            .ok_or("Projected primitive IDs missing")?;
        let plan = Self::from_model(model, Some(attachment.node))?;
        if mesh.primitives.len() != plan.parts.len() || ids.len() != plan.parts.len() {
            return Err("Canonical/material primitive coverage mismatch".into());
        }
        let mut start = 0usize;
        mesh.primitives
            .iter()
            .zip(ids)
            .zip(plan.parts)
            .map(|((&id, &projected), p)| {
                let primitive = canonical
                    .primitives
                    .get(id.index())
                    .ok_or("Canonical primitive missing")?;
                let corners = primitive
                    .triangles
                    .len()
                    .checked_mul(3)
                    .ok_or("Primitive corner count overflow")?;
                if projected != id.index()
                    || p.start != start
                    || p.count != corners
                    || p.index_count != corners
                    || p.preview_uv.len() != corners
                    || p.preview_uv.iter().flatten().any(|v| !v.is_finite())
                    || p.colors.is_some()
                    || p.pbr_uv.iter().any(|uv| {
                        uv.len() != corners || uv.iter().flatten().any(|v| !v.is_finite())
                    })
                    || p.tangents.is_some() != (p.preview.opaque_layers.len() == 7)
                    || p.tangents.as_ref().is_some_and(|uv| {
                        uv.len() != corners || uv.iter().flatten().any(|v| !v.is_finite())
                    })
                {
                    return Err("Nonordinary material corner projection mismatch".into());
                }
                start = start
                    .checked_add(corners)
                    .ok_or("Material range overflow")?;
                Ok(NonordinarySurface {
                    node,
                    primitive: id,
                    material: p.preview,
                    base_uv: p.preview_uv,
                    role_uv: (0..corners)
                        .map(|i| std::array::from_fn(|slot| p.pbr_uv[slot][i]))
                        .collect(),
                    last_layer_uv: p.tangents,
                })
            })
            .collect()
    }
    pub fn from_static_prop(model: &ImportedModel) -> Result<Self, String> {
        if model.stats.skins != 0 || model.stats.animations != 0 {
            return Err("Prop material preview requires a static contained source".into());
        }
        match &model.source {
            SourceScene::Glb(scene) => Self::from_gltf(model, scene, true),
            _ => Err("Bundled prop must be contained GLB".into()),
        }
    }
    pub fn apply(&self, rig: &mut SkinnedRig) -> Result<(), String> {
        if self.parts.iter().map(|p| p.count).sum::<usize>() != rig.vertices.len()
            || self.parts.iter().map(|p| p.index_count).sum::<usize>() != rig.indices.len()
        {
            return Err(
                "Native material parts do not match actual expanded workbench geometry".into(),
            );
        }
        rig.material_parts.clear();
        let mut index_start = 0usize;
        for p in &self.parts {
            let end = p.start.checked_add(p.count).ok_or("Material range")?;
            let index_end = index_start
                .checked_add(p.index_count)
                .ok_or("Material index range")?;
            if p.index_count > p.count
                || !p.index_count.is_multiple_of(3)
                || end > rig.vertices.len()
                || index_end > rig.indices.len()
                || rig.indices[index_start..index_end]
                    .iter()
                    .enumerate()
                    .any(|(i, &id)| id as usize != p.start + i)
            {
                return Err(
                    "Native material vertex/index range differs from expanded triangle order"
                        .into(),
                );
            }
            for (i, v) in rig.vertices[p.start..end].iter_mut().enumerate() {
                v.tex_coord = p.preview_uv[i];
                v.pbr_uv = std::array::from_fn(|slot| p.pbr_uv[slot][i]);
                v.tangent = p.tangents.as_ref().map_or([0.; 4], |t| t[i]);
                if let Some(colors) = &p.colors {
                    v.color = colors[i];
                }
            }
            rig.material_parts.push(MaterialPart {
                indices: index_start..index_end,
                material: p.preview.clone(),
            });
            index_start = index_end;
        }
        rig.material = self
            .parts
            .first()
            .ok_or("No source surfaces")?
            .preview
            .clone();
        rig.primitive_count = self.parts.len();
        Ok(())
    }
    pub(crate) fn has_active_morph_defaults(&self) -> bool {
        self.morph_weights.iter().any(|w| *w != 0.)
    }
    // Constant defaults are evaluated only for the working model. The same
    // original corner basis and target rows remain immutable for GLB export.
    pub(crate) fn apply_static_morph_mesh(
        &self,
        mesh: &mut crate::import_scene::MeshData,
    ) -> Result<(), String> {
        if !self.has_active_morph_defaults() {
            return Ok(());
        }
        for p in &self.parts {
            if p.morphs.len() != self.morph_weights.len() {
                return Err("Morph slot extent".into());
            }
            for i in 0..p.count {
                let j = p.start.checked_add(i).ok_or("Morph vertex range")?;
                let v = mesh.positions.get_mut(j).ok_or("Morph position range")?;
                *v = crate::morph_surface::evaluate_static_row(
                    *v,
                    &p.morphs,
                    &self.morph_weights,
                    i,
                    0,
                )?;
                let n = mesh.normals.get_mut(j).ok_or("Morph normal range")?;
                *n = crate::morph_surface::evaluate_static_row(
                    *n,
                    &p.morphs,
                    &self.morph_weights,
                    i,
                    1,
                )?;
            }
        }
        Ok(())
    }
    pub(crate) fn apply_static_morph_tangents(&self, rig: &mut SkinnedRig) -> Result<(), String> {
        if !self.has_active_morph_defaults() {
            return Ok(());
        }
        for p in &self.parts {
            if p.morphs.len() != self.morph_weights.len() {
                return Err("Morph slot extent".into());
            }
            for i in 0..p.count {
                let v = rig
                    .vertices
                    .get_mut(p.start.checked_add(i).ok_or("Morph vertex range")?)
                    .ok_or("Morph tangent range")?;
                if v.tangent[3] != 0. {
                    let [x, y, z, w] = v.tangent;
                    let t = crate::morph_surface::evaluate_static_row(
                        [x as f64, y as f64, z as f64],
                        &p.morphs,
                        &self.morph_weights,
                        i,
                        2,
                    )?;
                    let [x, y, z] = checked(t)?;
                    v.tangent = [x, y, z, w];
                } else if p.morphs.iter().any(|m| m.tangents.is_some()) {
                    return Err("Morph tangent missing original tangent".into());
                }
            }
        }
        Ok(())
    }
    pub fn append_to_rigged_glb(&self, geometry: &[u8]) -> Result<Vec<u8>, String> {
        self.append_to_rigged_glb_with_tangent_transform(geometry, m2m_scene::Affine64::IDENTITY)
    }
    pub fn append_to_rigged_glb_with_tangent_transform(
        &self,
        geometry: &[u8],
        transform: m2m_scene::Affine64,
    ) -> Result<Vec<u8>, String> {
        if self.layered_preview_only {
            return Err("FBX layered preview is supported; GLB export cannot preserve the native source layer graph".into());
        }
        if self.direct_source_only {
            return Err("FBX Phong bump/alpha/displacement roles require exact source-skin FBX; GLB cannot preserve their independent source views".into());
        }
        let parsed = m2m_glb::parse_glb(geometry).map_err(|e| e.to_string())?;
        let mut doc = parsed.json().clone();
        let mut bin = crate::full_glb_export::binary(geometry)?.to_vec();
        let mut views = doc["bufferViews"]
            .as_array()
            .ok_or("Missing rigged buffer views")?
            .clone();
        let mut accessors = doc["accessors"]
            .as_array()
            .ok_or("Missing rigged accessors")?
            .clone();
        let attributes = doc["meshes"][0]["primitives"][0]["attributes"].clone();
        let source_index = doc["meshes"][0]["primitives"][0]["indices"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or("Missing rigged index accessor")?;
        let source_indices =
            m2m_glb::read_accessor(&parsed, source_index).map_err(|e| e.to_string())?;
        let mut index_at = 0usize;
        for part in &self.parts {
            for i in 0..part.index_count {
                let actual = source_indices.index(index_at).map_err(|e| e.to_string())? as usize;
                if actual != part.start + i {
                    return Err(
                        "Rigged GLB index order differs from expanded source material ranges"
                            .into(),
                    );
                }
                index_at += 1;
            }
        }
        if index_at != source_indices.len() {
            return Err("Rigged GLB index inventory differs from source material ranges".into());
        }

        fn add(bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8]) -> Result<usize, String> {
            while !bin.len().is_multiple_of(4) {
                bin.push(0)
            }
            let at = bin.len();
            if at
                .checked_add(bytes.len())
                .is_none_or(|n| n > 64 * 1024 * 1024)
            {
                return Err("Textured skin GLB exceeds size bound".into());
            }
            bin.extend(bytes);
            views.push(json!({"buffer":0,"byteOffset":at,"byteLength":bytes.len()}));
            Ok(views.len() - 1)
        }
        let mut primitives = Vec::new();
        // Slice the existing packed vertex buffers by actual primitive range.
        // Do not duplicate every model vertex for each material.
        for p in &self.parts {
            let mut attrs = json!({});
            for (key, stride) in [
                ("POSITION", 12),
                ("NORMAL", 12),
                ("JOINTS_0", 8),
                ("WEIGHTS_0", 16),
            ] {
                let id = attributes[key].as_u64().ok_or("Missing rigged attribute")? as usize;
                let mut accessor = accessors
                    .get(id)
                    .ok_or("Missing rigged source accessor")?
                    .clone();
                let offset =
                    accessor["byteOffset"].as_u64().unwrap_or(0) as usize + p.start * stride;
                accessor["byteOffset"] = json!(offset);
                accessor["count"] = json!(p.count);
                if key == "POSITION" {
                    let view = &views[accessor["bufferView"]
                        .as_u64()
                        .ok_or("Missing position view")?
                        as usize];
                    let at = view["byteOffset"].as_u64().unwrap_or(0) as usize + offset;
                    let raw = bin
                        .get(at..at + p.count * stride)
                        .ok_or("Position view data extent")?;
                    let mut lo = [f32::INFINITY; 3];
                    let mut hi = [f32::NEG_INFINITY; 3];
                    for row in raw.as_chunks::<12>().0 {
                        for k in 0..3 {
                            let v = f32::from_le_bytes(row[k * 4..k * 4 + 4].try_into().unwrap());
                            lo[k] = lo[k].min(v);
                            hi[k] = hi[k].max(v);
                        }
                    }
                    accessor["min"] = json!(lo);
                    accessor["max"] = json!(hi);
                }
                attrs[key] = json!(accessors.len());
                accessors.push(accessor);
            }
            for (set, rows) in &p.uvs {
                let bytes = rows
                    .iter()
                    .flatten()
                    .copied()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>();
                let view = add(&mut bin, &mut views, &bytes)?;
                attrs[format!("TEXCOORD_{set}")] = json!(accessors.len());
                accessors.push(
                    json!({"bufferView":view,"componentType":5126,"count":p.count,"type":"VEC2"}),
                );
            }
            if let Some(rows) = &p.colors {
                let bytes = rows
                    .iter()
                    .flatten()
                    .copied()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>();
                let view = add(&mut bin, &mut views, &bytes)?;
                attrs["COLOR_0"] = json!(accessors.len());
                accessors.push(
                    json!({"bufferView":view,"componentType":5126,"count":p.count,"type":"VEC4"}),
                );
            }
            if let Some(rows) = &p.tangents {
                let rotated = rows
                    .iter()
                    .map(|t| {
                        // Translation does not alter tangent direction. Preserve
                        // identity source bytes including signed zero.
                        if transform.0[..9] == m2m_scene::Affine64::IDENTITY.0[..9] {
                            return Ok(*t);
                        }
                        let xyz = checked(transform.transform_vector([
                            t[0] as f64,
                            t[1] as f64,
                            t[2] as f64,
                        ]))?;
                        Ok([xyz[0], xyz[1], xyz[2], t[3]])
                    })
                    .collect::<Result<Vec<[f32; 4]>, String>>()?;
                let bytes = rotated
                    .into_iter()
                    .flatten()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>();
                let view = add(&mut bin, &mut views, &bytes)?;
                attrs["TANGENT"] = json!(accessors.len());
                accessors.push(
                    json!({"bufferView":view,"componentType":5126,"count":p.count,"type":"VEC4"}),
                );
            }
            let bytes = (0..p.index_count)
                .flat_map(|i| (i as u32).to_le_bytes())
                .collect::<Vec<_>>();
            let view = add(&mut bin, &mut views, &bytes)?;
            let id = accessors.len();
            accessors.push(
                json!({"bufferView":view,"componentType":5125,"count":p.index_count,"type":"SCALAR"}),
            );
            let mut prim = json!({"attributes":attrs,"indices":id});
            if !self.morph_names.is_empty() {
                if p.morphs.len() != self.morph_names.len() {
                    return Err("Rigged morph slot inventory differs from source".into());
                }
                let mut targets = Vec::new();
                for target in &p.morphs {
                    let mut row = json!({});
                    for (key, values) in [
                        ("POSITION", &target.positions),
                        ("NORMAL", &target.normals),
                        ("TANGENT", &target.tangents),
                    ] {
                        if let Some(values) = values {
                            if values.len() != p.count {
                                return Err("Rigged morph corner extent differs from source".into());
                            }
                            let rotated = values
                                .iter()
                                .map(|v| {
                                    if transform.0[..9] == m2m_scene::Affine64::IDENTITY.0[..9] {
                                        Ok(*v)
                                    } else {
                                        checked(transform.transform_vector(v.map(f64::from)))
                                    }
                                })
                                .collect::<Result<Vec<_>, String>>()?;
                            let bytes = rotated
                                .iter()
                                .flatten()
                                .copied()
                                .flat_map(f32::to_le_bytes)
                                .collect::<Vec<_>>();
                            let view = add(&mut bin, &mut views, &bytes)?;
                            let mut accessor = json!({"bufferView":view,"componentType":5126,"count":p.count,"type":"VEC3"});
                            if key == "POSITION" {
                                let mut lo = [f32::INFINITY; 3];
                                let mut hi = [f32::NEG_INFINITY; 3];
                                for v in &rotated {
                                    for i in 0..3 {
                                        lo[i] = lo[i].min(v[i]);
                                        hi[i] = hi[i].max(v[i]);
                                    }
                                }
                                accessor["min"] = json!(lo);
                                accessor["max"] = json!(hi);
                            }
                            row[key] = json!(accessors.len());
                            accessors.push(accessor);
                        }
                    }
                    targets.push(row);
                }
                prim["targets"] = json!(targets);
            } else if !p.morphs.is_empty() {
                return Err("Unrepresented rigged morph slots".into());
            }

            if let Some(m) = p.material {
                prim["material"] = json!(m);
            }
            primitives.push(prim);
        }
        let mut images = Vec::new();
        for (raw, bytes) in &self.images {
            let mut image = raw.clone();
            let object = image
                .as_object_mut()
                .ok_or("Invalid source image metadata")?;
            object.remove("uri");
            object.insert(
                "bufferView".into(),
                json!(add(&mut bin, &mut views, bytes)?),
            );
            images.push(image);
        }
        doc["meshes"][0]["primitives"] = json!(primitives);
        if !self.morph_names.is_empty() {
            doc["meshes"][0]["weights"] = json!(self.morph_weights);
            if self.morph_names.iter().all(Option::is_some) {
                doc["meshes"][0]["extras"]["targetNames"] = json!(self.morph_names);
            }
        }
        for (key, value) in [
            ("materials", self.materials.clone()),
            ("textures", self.textures.clone()),
            ("samplers", self.samplers.clone()),
            ("images", json!(images)),
        ] {
            if value.as_array().is_some_and(|v| !v.is_empty()) {
                doc[key] = value;
            } else {
                doc.as_object_mut()
                    .ok_or("Invalid rigged GLB document")?
                    .remove(key);
            }
        }
        if !self.extensions.is_empty() {
            doc["extensionsUsed"] = json!(self.extensions);
        }
        doc["bufferViews"] = json!(views);
        doc["accessors"] = json!(accessors);
        while !bin.len().is_multiple_of(4) {
            bin.push(0)
        }
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        crate::full_glb_export::encode(&doc, &bin)
    }
}
