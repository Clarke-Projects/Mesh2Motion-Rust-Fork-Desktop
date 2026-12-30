use super::*;

pub(super) fn map_materials(
    glb: &Glb,
    scene: &mut Scene,
    budget: &mut Budget,
    lim: &Limits,
) -> Result<()> {
    let json = glb.json();
    for (i, sampler) in array(json, "samplers", "/")?.iter().enumerate() {
        let at = format!("/samplers/{i}");
        known(
            sampler,
            &["name", "wrapS", "wrapT", "magFilter", "minFilter"],
            &at,
        )?;
        let wrap = |key| match opt_index(sampler, key, &at)?.unwrap_or(10497) {
            33071 => Ok(Wrap::Clamp),
            10497 => Ok(Wrap::Repeat),
            33648 => Ok(Wrap::Mirror),
            _ => Err(bad(&at, "invalid sampler wrap")),
        };
        let mag = match opt_index(sampler, "magFilter", &at)? {
            None => None,
            Some(9728) => Some(MagFilter::Nearest),
            Some(9729) => Some(MagFilter::Linear),
            _ => return Err(bad(&at, "invalid magnification filter")),
        };
        let min = match opt_index(sampler, "minFilter", &at)? {
            None => None,
            Some(9728) => Some(MinFilter::Nearest),
            Some(9729) => Some(MinFilter::Linear),
            Some(9984) => Some(MinFilter::NearestMipmapNearest),
            Some(9985) => Some(MinFilter::LinearMipmapNearest),
            Some(9986) => Some(MinFilter::NearestMipmapLinear),
            Some(9987) => Some(MinFilter::LinearMipmapLinear),
            _ => return Err(bad(&at, "invalid minification filter")),
        };
        // Sampler name is nonsemantic source metadata; sampler state survives.
        scene.samplers.push(Sampler {
            wrap_u: wrap("wrapS")?,
            wrap_v: wrap("wrapT")?,
            mag,
            min,
        });
    }
    for (i, image) in array(json, "images", "/")?.iter().enumerate() {
        let at = format!("/images/{i}");
        known(image, &["name", "bufferView", "mimeType"], &at)?;
        let mime = match image.get("mimeType").and_then(Value::as_str) {
            Some("image/png") => ImageMime::Png,
            Some("image/jpeg") => ImageMime::Jpeg,
            _ => return Err(unsupported(&at, "unsupported image MIME")),
        };
        let bytes =
            m2m_glb::read_buffer_view_bytes(glb, required_index(image, "bufferView", &at)?)?;
        reserve(&mut budget.encoded, bytes.len(), lim.encoded_bytes, &at)?;
        let [w, h] = image_dimensions(bytes, mime)
            .ok_or_else(|| bad(&at, "image header, MIME or dimensions invalid"))?;
        let pixels = (w as usize)
            .checked_mul(h as usize)
            .ok_or_else(|| limit(&at))?;
        reserve(&mut budget.pixels, pixels, lim.image_pixels, &at)?;
        scene.images.push(Image {
            name: name(image, &at)?,
            mime,
            encoded: bytes.to_vec(),
            sha256: None,
            dimensions: Some([w, h]),
        });
    }
    for (i, texture) in array(json, "textures", "/")?.iter().enumerate() {
        let at = format!("/textures/{i}");
        known(texture, &["name", "source", "sampler"], &at)?;
        scene.textures.push(Texture {
            name: name(texture, &at)?,
            image: ImageId::new(id(
                required_index(texture, "source", &at)?,
                scene.images.len(),
                &at,
            )?),
            sampler: opt_index(texture, "sampler", &at)?
                .map(|i| id(i, scene.samplers.len(), &at).map(SamplerId::new))
                .transpose()?,
        });
    }
    for (i, material) in array(json, "materials", "/")?.iter().enumerate() {
        let at = format!("/materials/{i}");
        known(
            material,
            &[
                "name",
                "pbrMetallicRoughness",
                "normalTexture",
                "occlusionTexture",
                "emissiveTexture",
                "emissiveFactor",
                "alphaMode",
                "alphaCutoff",
                "doubleSided",
                "extensions",
            ],
            &at,
        )?;
        let empty = serde_json::json!({});
        let pbr = material.get("pbrMetallicRoughness").unwrap_or(&empty);
        known(
            pbr,
            &[
                "baseColorFactor",
                "metallicFactor",
                "roughnessFactor",
                "baseColorTexture",
                "metallicRoughnessTexture",
            ],
            &at,
        )?;
        let mut textures = Vec::new();
        let texture_count = scene.textures.len();
        let mut props = GltfMaterialProperties::default();
        for (src, key, role, color_space, scalar) in [
            (
                pbr,
                "baseColorTexture",
                TextureRole::BaseColor,
                ColorSpace::Srgb,
                None,
            ),
            (
                pbr,
                "metallicRoughnessTexture",
                TextureRole::MetallicRoughness,
                ColorSpace::Linear,
                None,
            ),
            (
                material,
                "normalTexture",
                TextureRole::Normal,
                ColorSpace::Linear,
                Some("scale"),
            ),
            (
                material,
                "occlusionTexture",
                TextureRole::Occlusion,
                ColorSpace::Linear,
                Some("strength"),
            ),
            (
                material,
                "emissiveTexture",
                TextureRole::Emissive,
                ColorSpace::Srgb,
                None,
            ),
        ] {
            if let Some(info) = src.get(key) {
                let at = format!("{at}/{key}");
                textures.push(texture_binding(
                    info,
                    role,
                    color_space,
                    scalar,
                    texture_count,
                    &at,
                )?);
                if role == TextureRole::Normal {
                    props.normal_scale = optional_number(info, "scale", &at)?;
                }
                if role == TextureRole::Occlusion {
                    props.occlusion_strength = optional_number(info, "strength", &at)?;
                }
            }
        }
        if let Some(extensions) = material.get("extensions") {
            apply_material_extensions(extensions, &mut props, &mut textures, texture_count, &at)?;
        }
        let alpha = match material.get("alphaMode").map(|v| v.as_str()) {
            None | Some(Some("OPAQUE")) => AlphaMode::Opaque,
            Some(Some("BLEND")) => AlphaMode::Blend,
            Some(Some("MASK")) => AlphaMode::Mask {
                cutoff: optional_number(material, "alphaCutoff", &at)?.unwrap_or(0.5),
            },
            _ => return Err(bad(&at, "invalid alpha mode")),
        };
        // Non-MASK cutoff is unused by glTF semantics; malformed values are
        // still rejected and nondefault unused authored cutoff refused.
        if !matches!(alpha, AlphaMode::Mask { .. })
            && optional_number(material, "alphaCutoff", &at)?.is_some_and(|v| v != 0.5)
        {
            return Err(unsupported(
                &at,
                "nondefault inactive alpha cutoff not represented",
            ));
        }
        reserve(&mut budget.refs, textures.len(), lim.references, &at)?;
        scene.materials.push(Material {
            name: name(material, &at)?,
            model: MaterialModel::Pbr {
                base: default_vector(pbr, "baseColorFactor", [1.; 4], &at)?,
                metallic: optional_number(pbr, "metallicFactor", &at)?.unwrap_or(1.),
                roughness: optional_number(pbr, "roughnessFactor", &at)?.unwrap_or(1.),
                emissive: default_vector(material, "emissiveFactor", [0.; 3], &at)?,
            },
            alpha,
            double_sided: optional_bool(material, "doubleSided", &at)?,
            gltf: Some(props),
            textures,
        });
    }
    Ok(())
}

/// Core and extension texture infos use the same contained image/sampler/UV
/// graph. Only the exact textureInfo fields represented by the domain are
/// accepted, including exact KHR_texture_transform and its UV-set override.
fn texture_binding(
    info: &Value,
    role: TextureRole,
    color_space: ColorSpace,
    scalar: Option<&str>,
    texture_count: usize,
    at: &str,
) -> Result<TextureBinding> {
    let mut fields = vec!["index", "texCoord", "extensions"];
    if let Some(s) = scalar {
        fields.push(s);
    }
    known(info, &fields, at)?;
    let mut uv_set = opt_index(info, "texCoord", at)?.unwrap_or(0);
    let mut offset = [0.; 2];
    let mut scale = [1.; 2];
    let mut rotation = 0.;
    if let Some(ext) = info.get("extensions") {
        known(ext, &["KHR_texture_transform"], at)?;
        if let Some(t) = ext.get("KHR_texture_transform") {
            known(t, &["offset", "scale", "rotation", "texCoord"], at)?;
            offset = default_vector(t, "offset", [0.; 2], at)?;
            scale = default_vector(t, "scale", [1.; 2], at)?;
            rotation = optional_number(t, "rotation", at)?.unwrap_or(0.);
            uv_set = opt_index(t, "texCoord", at)?.unwrap_or(uv_set);
        }
    }
    Ok(TextureBinding {
        role,
        color_space,
        texture: TextureId::new(id(required_index(info, "index", at)?, texture_count, at)?),
        uv_set: u16::try_from(uv_set).map_err(|_| limit(at))?,
        offset,
        scale,
        rotation,
    })
}

/// Reuse the qualified extension decoder for the active legacy preview's
/// scalar dielectric projection without decoding unrelated scene geometry.
/// The returned bindings identify authored strength/color maps separately;
/// the caller must report any map it cannot render.
pub fn project_gltf_dielectric(
    material: Option<&Value>,
    texture_count: usize,
) -> Result<(GltfMaterialProperties, Vec<TextureBinding>)> {
    let mut props = GltfMaterialProperties::default();
    let mut textures = Vec::new();
    if let Some(extensions) = material.and_then(|m| m.get("extensions")) {
        let at = "/materials/preview";
        let selected = object(extensions, &format!("{at}/extensions"))?
            .iter()
            .filter(|(name, _)| {
                matches!(
                    name.as_str(),
                    "KHR_materials_ior" | "KHR_materials_specular" | "KHR_materials_clearcoat"
                )
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        apply_material_extensions(
            &Value::Object(selected),
            &mut props,
            &mut textures,
            texture_count,
            at,
        )?;
        // Same scalar domain as strict GLB/scene validation. This projection
        // does not instantiate a whole validated scene merely to read factors.
        if props
            .ior
            .is_some_and(|v| !v.is_finite() || !(v == 0. || v >= 1.))
        {
            return Err(bad(at, "invalid glTF IOR"));
        }
        if let Some(coat) = &props.clearcoat {
            if coat
                .factor
                .is_some_and(|v| !v.is_finite() || !(0. ..=1.).contains(&v))
                || coat
                    .roughness_factor
                    .is_some_and(|v| !v.is_finite() || !(0. ..=1.).contains(&v))
            {
                return Err(bad(at, "invalid glTF clearcoat factors"));
            }
        }
        if let Some(specular) = &props.specular {
            if specular
                .factor
                .is_some_and(|v| !v.is_finite() || !(0. ..=1.).contains(&v))
                || specular
                    .color_factor
                    .is_some_and(|rgb| rgb.iter().any(|v| !v.is_finite() || *v < 0.))
            {
                return Err(bad(at, "invalid glTF specular factors"));
            }
        }
    }
    Ok((props, textures))
}

/// KHR material extensions with exact authored optional values. No fallback
/// conversion to core PBR, no factor clamping and no implicit source fields.
fn apply_material_extensions(
    extensions: &Value,
    props: &mut GltfMaterialProperties,
    textures: &mut Vec<TextureBinding>,
    texture_count: usize,
    at: &str,
) -> Result<()> {
    for (extension, payload) in object(extensions, &format!("{at}/extensions"))? {
        let at = format!("{at}/extensions/{extension}");
        match extension.as_str() {
            "KHR_materials_ior" => {
                known(payload, &["ior"], &at)?;
                props.ior = optional_number(payload, "ior", &at)?;
            }
            "KHR_materials_specular" => {
                known(
                    payload,
                    &[
                        "specularFactor",
                        "specularColorFactor",
                        "specularTexture",
                        "specularColorTexture",
                    ],
                    &at,
                )?;
                props.specular = Some(GltfSpecular {
                    factor: optional_number(payload, "specularFactor", &at)?,
                    color_factor: payload
                        .get("specularColorFactor")
                        .map(|v| vecn(v, &at))
                        .transpose()?,
                });
                for (key, role, space) in [
                    (
                        "specularTexture",
                        TextureRole::SpecularStrength,
                        ColorSpace::Linear,
                    ),
                    (
                        "specularColorTexture",
                        TextureRole::SpecularColor,
                        ColorSpace::Srgb,
                    ),
                ] {
                    if let Some(info) = payload.get(key) {
                        textures.push(texture_binding(
                            info,
                            role,
                            space,
                            None,
                            texture_count,
                            &format!("{at}/{key}"),
                        )?);
                    }
                }
            }
            "KHR_materials_clearcoat" => {
                known(
                    payload,
                    &[
                        "clearcoatFactor",
                        "clearcoatRoughnessFactor",
                        "clearcoatTexture",
                        "clearcoatRoughnessTexture",
                        "clearcoatNormalTexture",
                    ],
                    &at,
                )?;
                let normal_scale = payload
                    .get("clearcoatNormalTexture")
                    .map(|info| optional_number(info, "scale", &at))
                    .transpose()?
                    .flatten();
                props.clearcoat = Some(GltfClearcoat {
                    factor: optional_number(payload, "clearcoatFactor", &at)?,
                    roughness_factor: optional_number(payload, "clearcoatRoughnessFactor", &at)?,
                    normal_scale,
                });
                for (key, role, scalar) in [
                    ("clearcoatTexture", TextureRole::Clearcoat, None),
                    (
                        "clearcoatRoughnessTexture",
                        TextureRole::ClearcoatRoughness,
                        None,
                    ),
                    (
                        "clearcoatNormalTexture",
                        TextureRole::ClearcoatNormal,
                        Some("scale"),
                    ),
                ] {
                    if let Some(info) = payload.get(key) {
                        textures.push(texture_binding(
                            info,
                            role,
                            ColorSpace::Linear,
                            scalar,
                            texture_count,
                            &format!("{at}/{key}"),
                        )?);
                    }
                }
            }
            _ => return Err(unsupported(&at, "unsupported material extension")),
        }
    }
    Ok(())
}

// Header-only dimension proof; original encoded bytes preserved. This does
// not claim decoded pixels, integrity CRCs, or JPEG scan validity.
pub(crate) fn image_dimensions(bytes: &[u8], mime: ImageMime) -> Option<[u32; 2]> {
    let be32 = |v: &[u8]| u32::from_be_bytes(v.try_into().ok().unwrap_or([0; 4]));
    match mime {
        ImageMime::Png => {
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                || bytes.len() < 45
                || bytes.get(8..16) != Some(b"\0\0\0\rIHDR")
                || !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
            {
                return None;
            }
            let w = be32(bytes.get(16..20)?);
            let h = be32(bytes.get(20..24)?);
            (w > 0 && h > 0).then_some([w, h])
        }
        ImageMime::Jpeg => {
            if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
                return None;
            }
            let mut off = 2usize;
            while off < bytes.len() {
                if *bytes.get(off)? != 0xff {
                    return None;
                }
                off += 1;
                while bytes.get(off) == Some(&0xff) {
                    off += 1;
                }
                let marker = *bytes.get(off)?;
                off += 1;
                if matches!(marker, 0xda | 0xd9) {
                    return None;
                }
                if matches!(marker, 0x01 | 0xd0..=0xd7) {
                    continue;
                }
                let len = u16::from_be_bytes(bytes.get(off..off + 2)?.try_into().ok()?) as usize;
                if len < 2 || off.checked_add(len)? > bytes.len() {
                    return None;
                }
                if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
                    if len < 7 {
                        return None;
                    }
                    let h =
                        u16::from_be_bytes(bytes.get(off + 3..off + 5)?.try_into().ok()?) as u32;
                    let w =
                        u16::from_be_bytes(bytes.get(off + 5..off + 7)?.try_into().ok()?) as u32;
                    return (w > 0 && h > 0).then_some([w, h]);
                }
                off += len;
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dielectric_projection_reuses_typed_source_and_reports_map_bindings() {
        let authored = serde_json::json!({"extensions":{
            "KHR_materials_ior":{"ior":1.45},
            "KHR_materials_specular":{"specularFactor":0.4,"specularColorFactor":[2.,1.,0.],
                "specularTexture":{"index":0,"texCoord":3},
                "specularColorTexture":{"index":1,"texCoord":2}},
            "KHR_materials_sheen":{"sheenColorFactor":[1.,1.,1.]}
        }});
        let (props, bindings) = project_gltf_dielectric(Some(&authored), 2).unwrap();
        assert_eq!(props.ior, Some(1.45));
        let spec = props.specular.unwrap();
        assert_eq!(spec.factor, Some(0.4));
        assert_eq!(spec.color_factor, Some([2., 1., 0.]));
        assert_eq!(bindings.len(), 2);
        assert!(bindings
            .iter()
            .any(|b| b.role == TextureRole::SpecularStrength && b.uv_set == 3));
        assert!(bindings
            .iter()
            .any(|b| b.role == TextureRole::SpecularColor && b.uv_set == 2));
        for invalid in [
            serde_json::json!({"extensions":{"KHR_materials_ior":{"ior":0.5}}}),
            serde_json::json!({"extensions":{"KHR_materials_specular":{"specularFactor":1.1}}}),
            serde_json::json!({"extensions":{"KHR_materials_specular":{"specularColorFactor":[1.,-1.,1.]}}}),
            serde_json::json!({"extensions":{"KHR_materials_specular":{"specularTexture":{"index":3}}}}),
        ] {
            assert!(project_gltf_dielectric(Some(&invalid), 2).is_err());
        }
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn exact_khr_factors_bind_each_texture_role_and_uv_without_defaults() {
        let mut props = GltfMaterialProperties::default();
        let mut textures = Vec::new();
        let ext = json!({
            "KHR_materials_ior":{"ior":1.4500000476837158},
            "KHR_materials_specular":{
                "specularFactor":0.9512194991111755,
                "specularColorFactor":[2.3713576793670654,2.3713576793670654,2.3713576793670654],
                "specularTexture":{"index":2,"texCoord":1},
                "specularColorTexture":{"index":1,"texCoord":2}
            },
            "KHR_materials_clearcoat":{
                "clearcoatFactor":0.3,
                "clearcoatRoughnessFactor":0.4,
                "clearcoatTexture":{"index":0,"texCoord":1},
                "clearcoatRoughnessTexture":{"index":1,"texCoord":2},
                "clearcoatNormalTexture":{"index":2,"texCoord":3,"scale":-0.25}
            }
        });
        apply_material_extensions(&ext, &mut props, &mut textures, 3, "/materials/0").unwrap();
        assert_eq!(props.ior, Some(1.4500000476837158));
        let specular = props.specular.as_ref().unwrap();
        assert_eq!(specular.factor, Some(0.9512194991111755));
        assert_eq!(specular.color_factor, Some([2.3713576793670654; 3]));
        let clearcoat = props.clearcoat.as_ref().unwrap();
        assert_eq!(clearcoat.factor, Some(0.3));
        assert_eq!(clearcoat.roughness_factor, Some(0.4));
        assert_eq!(clearcoat.normal_scale, Some(-0.25));
        assert_eq!(props.normal_scale, None);
        assert_eq!(props.occlusion_strength, None);
        let got: Vec<_> = textures
            .iter()
            .map(|t| (t.role, t.texture.index(), t.uv_set, t.color_space))
            .collect();
        assert_eq!(
            got,
            [
                (TextureRole::Clearcoat, 0, 1, ColorSpace::Linear),
                (TextureRole::ClearcoatRoughness, 1, 2, ColorSpace::Linear),
                (TextureRole::ClearcoatNormal, 2, 3, ColorSpace::Linear),
                (TextureRole::SpecularStrength, 2, 1, ColorSpace::Linear),
                (TextureRole::SpecularColor, 1, 2, ColorSpace::Srgb),
            ]
        );
        assert!(textures
            .iter()
            .all(|t| t.offset == [0.; 2] && t.scale == [1.; 2] && t.rotation == 0.));
    }

    #[test]
    fn malformed_or_unsupported_extension_fields_never_silently_disappear() {
        for ext in [
            json!({"KHR_materials_transmission":{"transmissionFactor":0.4}}),
            json!({"KHR_materials_specular":{"specularColorFactor":[1,2]}}),
            json!({"KHR_materials_ior":{"ior":"1.45"}}),
            json!({"KHR_materials_clearcoat":{"clearcoatFactor":0.4,"futureProperty":1}}),
            json!({"KHR_materials_specular":{"specularTexture":{"index":9}}}),
            json!({"KHR_materials_specular":{"specularTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[0.2,0.3,0.4]}}}}}),
        ] {
            assert!(apply_material_extensions(
                &ext,
                &mut GltfMaterialProperties::default(),
                &mut vec![],
                3,
                "/materials/0"
            )
            .is_err());
        }
    }
    #[test]
    fn actual_wolf3d_material_resource_graph_is_independently_qualified() {
        // Independently qualify the contained material/resource graph at the
        // material stage, without depending on morph geometry evaluation.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let bytes = std::fs::read(
            root.join("native-assets/test-files/human-interleaved-buffer-mesh.glb"),
        )
        .unwrap();
        let glb = m2m_glb::parse_glb_strict(&bytes, &StrictLimits::default()).unwrap();
        let mut scene = Scene::default();
        map_materials(&glb, &mut scene, &mut Budget::default(), &Limits::default()).unwrap();
        let actual = scene.validate(&Limits::default()).unwrap();
        let scene = actual.scene();
        assert_eq!(
            (
                scene.materials.len(),
                scene.images.len(),
                scene.samplers.len()
            ),
            (8, 15, 3)
        );
        assert_eq!(
            scene
                .images
                .iter()
                .map(|im| im
                    .dimensions
                    .unwrap()
                    .into_iter()
                    .map(u64::from)
                    .product::<u64>())
                .sum::<u64>(),
            5_656_584
        );
        assert_eq!(scene.samplers[0].mag, None);
        assert_eq!(scene.samplers[2].wrap_u, Wrap::Clamp);
        let body = scene
            .materials
            .iter()
            .find(|m| m.name == "Wolf3D_Body")
            .unwrap()
            .gltf
            .as_ref()
            .unwrap();
        assert_eq!(body.ior, Some(1.4500000476837158));
        assert_eq!(
            body.specular.as_ref().unwrap().color_factor,
            Some([2.3713576793670654; 3])
        );
        for (index, image) in scene.images.iter().enumerate() {
            let view = glb.json()["images"][index]["bufferView"].as_u64().unwrap() as usize;
            assert_eq!(
                image.encoded,
                m2m_glb::read_buffer_view_bytes(&glb, view).unwrap()
            );
            assert_eq!(image.mime, ImageMime::Jpeg);
        }
    }
}
