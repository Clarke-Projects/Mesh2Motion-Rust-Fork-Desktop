#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use m2m_glb_scene::*;
use m2m_scene::*;
use serde_json::{json, Value};

struct Fixture {
    bin: Vec<u8>,
    accessors: Vec<Value>,
    views: Vec<Value>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            bin: vec![],
            accessors: vec![],
            views: vec![],
        }
    }
    fn floats<const N: usize>(&mut self, values: &[[f32; N]], shape: &str) -> usize {
        let bytes: Vec<_> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        self.raw(&bytes, values.len(), shape, 5126, false)
    }
    fn raw(
        &mut self,
        bytes: &[u8],
        count: usize,
        shape: &str,
        component: u32,
        normalized: bool,
    ) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let start = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let view = self.views.len();
        self.views
            .push(json!({"buffer":0,"byteOffset":start,"byteLength":bytes.len()}));
        let index = self.accessors.len();
        self.accessors.push(json!({"bufferView":view,"componentType":component,"count":count,"type":shape,"normalized":normalized}));
        index
    }
    fn glb(mut self, mut root: Value) -> Vec<u8> {
        root["asset"] = json!({"version":"2.0"});
        root["buffers"] = json!([{"byteLength":self.bin.len()}]);
        root["bufferViews"] = json!(self.views);
        root["accessors"] = json!(self.accessors);
        let mut metadata = root.to_string().into_bytes();
        while !metadata.len().is_multiple_of(4) {
            metadata.push(b' ');
        }
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let total = 12 + 8 + metadata.len() + 8 + self.bin.len();
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend((metadata.len() as u32).to_le_bytes());
        out.extend(0x4e4f534au32.to_le_bytes());
        out.extend(metadata);
        out.extend((self.bin.len() as u32).to_le_bytes());
        out.extend(0x004e4942u32.to_le_bytes());
        out.extend(self.bin);
        out
    }
}

#[test]
fn core_geometry_material_graph_and_multiple_color_uv_sets() {
    let mut f = Fixture::new();
    let pos = f.floats(&[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], "VEC3");
    let uv0 = f.floats(&[[0., 0.], [1., 0.], [0., 1.]], "VEC2");
    let uv1 = f.raw(&[0, 255, 255, 255, 0, 0], 3, "VEC2", 5121, true);
    let col0 = f.floats(&[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], "VEC3");
    let col1 = f.raw(
        &[255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 0],
        3,
        "VEC4",
        5121,
        true,
    );
    let index = f.raw(&[2, 0, 1], 3, "SCALAR", 5121, false);
    let attrs =
        json!({"POSITION":pos,"TEXCOORD_0":uv0,"TEXCOORD_1":uv1,"COLOR_0":col0,"COLOR_1":col1});
    let data=f.glb(json!({
        "nodes":[{"name":"shared","mesh":0,"translation":[3,4,5]},{"name":"shared","mesh":0,"scale":[2,-3,1]}],
        "scenes":[{"nodes":[0,1]},{"nodes":[0]}],"scene":0,
        "meshes":[{"primitives":[{"attributes":attrs.clone(),"indices":index,"material":0},{"attributes":attrs,"material":1}]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}},{"doubleSided":true,"alphaMode":"MASK","alphaCutoff":0.2}]
    }));
    let v = decode(&data, &ImportLimits::default()).unwrap();
    let s = v.scene();
    assert_eq!(s.nodes.len(), 2);
    assert_eq!(s.meshes.len(), 1);
    assert_eq!(s.primitives.len(), 2);
    assert_eq!(s.nodes[0].source_id.as_deref(), Some("0"));
    assert_eq!(s.nodes[0].name, s.nodes[1].name);
    assert_eq!(
        v.world(NodeId::new(1))
            .unwrap()
            .transform_point([1., 2., 3.]),
        [2., -6., 3.]
    );
    let a = &s.primitives[0];
    assert_eq!(a.corner_to_position, [2, 0, 1]);
    assert_eq!(a.triangles, [[0, 1, 2]]);
    assert_eq!(a.material, Some(MaterialId::new(0)));
    assert_eq!(s.primitives[1].material, Some(MaterialId::new(1)));
    assert_eq!(a.uv_sets[1].corners, [[0., 0.], [0., 1.], [1., 1.]]);
    assert_eq!(a.color_sets[0].components, ColorComponents::Rgb);
    assert_eq!(a.color_sets[0].corners[0], [0., 0., 1., 1.]);
    assert_eq!(a.color_sets[1].corners[1], [1., 0., 0., 128. / 255.]);
    assert_eq!(s.materials[1].alpha, AlphaMode::Mask { cutoff: 0.2 });
    assert!(s.materials[0].gltf.is_some());
}

#[test]
fn detached_palette_and_cubic_channels_keep_exact_values_and_signs() {
    let mut f = Fixture::new();
    let ib = f.floats(
        &[[
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., -2., 1., 0., 1.,
        ]],
        "MAT4",
    );
    let times = f.floats(&[[0.], [2.]], "SCALAR");
    let cubic = f.floats(
        &[
            [0., 0., 0., 0.],
            [0., 0., 0., 1.],
            [1., 2., 3., 4.],
            [-1., -2., -3., -4.],
            [0., 0., 1., 0.],
            [0., 1., 1., 0.],
        ],
        "VEC4",
    );
    let step = f.floats(&[[1., 1., 1.], [-1., 2., 3.]], "VEC3");
    let data=f.glb(json!({
        "nodes":[{"name":"bone","children":[1]},{"name":"bone","translation":[2,1,0]}],
        "scenes":[{"nodes":[0]}],"scene":0,
        "skins":[{"joints":[1],"inverseBindMatrices":ib,"skeleton":0}],
        "animations":[{"name":"motion","samplers":[{"input":times,"output":cubic,"interpolation":"CUBICSPLINE"},{"input":times,"output":step,"interpolation":"STEP"}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"rotation"}},{"sampler":1,"target":{"node":0,"path":"scale"}}]}]
    }));
    let v = decode(&data, &ImportLimits::default()).unwrap();
    let s = v.scene();
    assert!(s.meshes.is_empty() && s.bindings.is_empty());
    assert_eq!(
        s.skins[0].inverse_bind_palette.as_ref().unwrap()[0],
        Affine64::translation([-2., 1., 0.])
    );
    assert_eq!(s.clips[0].duration, 2.);
    let ChannelValue::Rotation(track) = &s.clips[0].channels[0].values else {
        panic!("rotation expected")
    };
    assert_eq!(track.interpolation, Interpolation::CubicSpline);
    assert_eq!(track.keys[0].out_tangent, Some([1., 2., 3., 4.]));
    assert_eq!(track.keys[1].in_tangent, Some([-1., -2., -3., -4.]));
    assert_eq!(track.keys[1].value, [0., 0., 1., 0.]);
    let ChannelValue::Scale(track) = &s.clips[0].channels[1].values else {
        panic!("scale expected")
    };
    assert_eq!(track.keys[1].value, [-1., 2., 3.]);
}

fn assert_source_material_and_color_evidence(scene: &Scene, source: &m2m_glb::Glb, path: &str) {
    let json = source.json();
    let materials = json
        .get("materials")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    assert_eq!(scene.materials.len(), materials.len(), "{path}");
    for (i, (mat, original)) in scene.materials.iter().zip(materials).enumerate() {
        let props = mat.gltf.as_ref().unwrap();
        let extensions = &original["extensions"];
        assert_eq!(
            props.ior,
            extensions["KHR_materials_ior"]["ior"].as_f64(),
            "{path} material {i} IOR"
        );
        if let Some(specular) = extensions.get("KHR_materials_specular") {
            let actual = props.specular.as_ref().unwrap();
            assert_eq!(
                actual.factor,
                specular["specularFactor"].as_f64(),
                "{path} specular factor"
            );
            let expected = specular["specularColorFactor"]
                .as_array()
                .map(|v| std::array::from_fn(|i| v[i].as_f64().unwrap()));
            assert_eq!(actual.color_factor, expected, "{path} specular color");
        } else {
            assert!(props.specular.is_none());
        }
        if let Some(clearcoat) = extensions.get("KHR_materials_clearcoat") {
            let actual = props.clearcoat.as_ref().unwrap();
            assert_eq!(
                actual.factor,
                clearcoat["clearcoatFactor"].as_f64(),
                "{path} clearcoat factor"
            );
            assert_eq!(
                actual.roughness_factor,
                clearcoat["clearcoatRoughnessFactor"].as_f64(),
                "{path} clearcoat roughness"
            );
        } else {
            assert!(props.clearcoat.is_none());
        }
    }
    let meshes = json
        .get("meshes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    assert_eq!(scene.meshes.len(), meshes.len(), "{path}");
    for (mesh, original) in scene.meshes.iter().zip(meshes) {
        let prims = original["primitives"].as_array().unwrap();
        assert_eq!(mesh.primitives.len(), prims.len(), "{path}");
        for (primitive_id, original) in mesh.primitives.iter().zip(prims) {
            let primitive = &scene.primitives[primitive_id.index()];
            assert_eq!(
                primitive.material.map(MaterialId::index),
                original["material"].as_u64().map(|v| v as usize),
                "{path}"
            );
            let attrs = original["attributes"].as_object().unwrap();
            let color_count = attrs.keys().filter(|n| n.starts_with("COLOR_")).count();
            assert_eq!(primitive.color_sets.len(), color_count, "{path}");
            for colors in &primitive.color_sets {
                let key = format!("COLOR_{}", colors.set);
                let idx = attrs[&key].as_u64().unwrap() as usize;
                let components = match json["accessors"][idx]["type"].as_str().unwrap() {
                    "VEC3" => 3,
                    "VEC4" => 4,
                    _ => panic!("invalid source color type"),
                };
                assert_eq!(
                    colors.components,
                    if components == 3 {
                        ColorComponents::Rgb
                    } else {
                        ColorComponents::Rgba
                    }
                );
                assert_eq!(colors.color_space, ColorSpace::Linear);
                let a = m2m_glb::read_accessor(source, idx).unwrap();
                for (corner, point) in primitive.corner_to_position.iter().enumerate() {
                    let mut expected = [1.; 4];
                    for (component, value) in expected.iter_mut().enumerate().take(components) {
                        let j = *point as usize * components + component;
                        *value = match &a {
                            m2m_glb::Accessor::Float(v) => f64::from(v[j]),
                            m2m_glb::Accessor::U8(v) => f64::from(v[j]) / 255.,
                            m2m_glb::Accessor::U16(v) => f64::from(v[j]) / 65535.,
                            _ => panic!("unexpected source color encoding"),
                        };
                    }
                    assert_eq!(colors.corners[corner], expected, "{path} {key} {corner}");
                }
            }
        }
    }
}
fn assert_source_morph_evidence(scene: &Scene, source: &m2m_glb::Glb, path: &str) {
    let json = source.json();
    let meshes = json
        .get("meshes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut authored = 0;
    let mut nonzero = 0;
    for (mesh, original) in scene.meshes.iter().zip(meshes) {
        let expected = original
            .get("weights")
            .and_then(Value::as_array)
            .map(|w| w.iter().map(|n| n.as_f64().unwrap()).collect::<Vec<_>>());
        assert_eq!(mesh.default_morph_weights, expected, "{path} mesh weights");
        if let Some(names) = original
            .get("extras")
            .and_then(|e| e.get("targetNames"))
            .and_then(Value::as_array)
        {
            assert_eq!(mesh.morph_slots.len(), names.len());
            for (slot, name) in mesh.morph_slots.iter().zip(names) {
                assert_eq!(slot.name.as_deref(), name.as_str());
            }
        }
        for (id, original) in mesh
            .primitives
            .iter()
            .zip(original["primitives"].as_array().unwrap())
        {
            let primitive = &scene.primitives[id.index()];
            let targets = original
                .get("targets")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            assert_eq!(primitive.morph_targets.len(), targets.len(), "{path}");
            for (target, original) in primitive.morph_targets.iter().zip(targets) {
                if let Some(index) = original["POSITION"].as_u64() {
                    let m2m_glb::Accessor::Float(delta) =
                        m2m_glb::read_accessor(source, index as usize).unwrap()
                    else {
                        panic!("expected position morph deltas")
                    };
                    let expected = delta
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|v| v.map(f64::from))
                        .collect::<Vec<_>>();
                    assert_eq!(
                        target.position_deltas.as_ref().unwrap(),
                        &expected,
                        "{path}"
                    );
                    authored += 1;
                    nonzero += usize::from(delta.iter().any(|v| *v != 0.));
                } else {
                    assert!(target.position_deltas.is_none());
                }
            }
        }
    }
    for (node, original) in scene.nodes.iter().zip(json["nodes"].as_array().unwrap()) {
        if let Some(instance) = &node.instance {
            let expected = original
                .get("weights")
                .and_then(Value::as_array)
                .map(|w| w.iter().map(|n| n.as_f64().unwrap()).collect::<Vec<_>>());
            assert_eq!(instance.morph_weights, expected);
        }
    }
    if path.ends_with("human-interleaved-buffer-mesh.glb") {
        assert_eq!((authored, nonzero), (8, 3));
        assert_eq!(
            (
                scene.meshes.len(),
                scene.materials.len(),
                scene.images.len(),
                scene.samplers.len()
            ),
            (9, 8, 15, 3)
        );
    }
}

#[test]
fn real_decoder_corpus_preserves_all_scenes_including_actual_morph_targets() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../../m2m-glb/tests/fixtures/legacy-decoder.tsv");
    let owned = include_str!("../../m2m-glb/tests/fixtures/owned-decoder.tsv");
    let mut accepted = 0;
    let mut failures = vec![];
    for row in manifest.lines().chain(owned.lines()) {
        let path = row.splitn(5, '\t').nth(4).unwrap();
        let bytes = std::fs::read(native_asset_path::resolve(&root, path)).unwrap();
        match decode(&bytes, &ImportLimits::default()) {
            Ok(v) => {
                let source = m2m_glb::parse_glb(&bytes).unwrap();
                let json = source.json();
                let s = v.scene();
                assert_source_material_and_color_evidence(s, &source, path);
                assert_eq!(
                    s.nodes.len(),
                    json["nodes"].as_array().unwrap().len(),
                    "{path}"
                );
                for (skin_i, skin) in s.skins.iter().enumerate() {
                    let actual = skin.inverse_bind_palette.as_ref().unwrap();
                    let a = json["skins"][skin_i]["inverseBindMatrices"]
                        .as_u64()
                        .unwrap() as usize;
                    let original = m2m_glb::read_accessor(&source, a).unwrap();
                    assert_eq!(actual.len(), skin.joints.len());
                    for (i, value) in actual.iter().enumerate() {
                        let m = original.mat4(i).unwrap();
                        let expected = [
                            m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13],
                            m[14],
                        ]
                        .map(f64::from);
                        assert_eq!(*value, Affine64(expected), "{path} IBM {i}");
                    }
                }
                assert_source_morph_evidence(s, &source, path);
                if path.contains("/animations/") {
                    assert!(s.meshes.is_empty() && s.bindings.is_empty());
                    assert!(!s.skins.is_empty());
                    assert_eq!(s.clips.len(), json["animations"].as_array().unwrap().len());
                    assert_eq!(
                        s.clips[0].channels.len(),
                        json["animations"][0]["channels"].as_array().unwrap().len()
                    );
                }
                if path.ends_with("shark/model.glb") {
                    assert_eq!(s.meshes.len(), 2);
                    assert_eq!(s.bindings.len(), 2);
                    assert_eq!(s.skins.len(), 1);
                    assert_eq!(s.bindings[0].skin, s.bindings[1].skin);
                    assert_ne!(s.bindings[0].mesh, s.bindings[1].mesh);
                }
                for (i, image) in s.images.iter().enumerate() {
                    let view = json["images"][i]["bufferView"].as_u64().unwrap() as usize;
                    assert_eq!(
                        image.encoded,
                        m2m_glb::read_buffer_view_bytes(&source, view).unwrap()
                    );
                }
                accepted += 1;
            }
            other => failures.push(format!(
                "{path}: {}",
                match other {
                    Ok(_) => "unexpected acceptance".into(),
                    Err(e) => e.to_string(),
                }
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(accepted, 22);
}

#[test]
fn full_khr_texture_graph_preserves_shared_image_slots_uv_and_factors() {
    let png: &[u8] = include_bytes!("../../m2m-scene/tests/fixtures/asymmetric-embedded.png");
    let mut f = Fixture::new();
    let pos = f.floats(&[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], "VEC3");
    let uv0 = f.floats(&[[0., 0.], [1., 0.], [0., 1.]], "VEC2");
    let uv1 = f.floats(&[[0.25, 0.5], [0.5, 0.5], [0.5, 0.75]], "VEC2");
    while !f.bin.len().is_multiple_of(4) {
        f.bin.push(0);
    }
    let offset = f.bin.len();
    f.bin.extend_from_slice(png);
    let view = f.views.len();
    f.views
        .push(json!({"buffer":0,"byteOffset":offset,"byteLength":png.len()}));
    let bytes=f.glb(json!({
        "extensionsUsed":["KHR_materials_ior","KHR_materials_specular","KHR_materials_clearcoat"],
        "textures":[{"source":0,"sampler":0},{"source":0,"sampler":1}],
        "images":[{"name":"shared","bufferView":view,"mimeType":"image/png"}],
        "samplers":[{"wrapS":33071,"minFilter":9984},{"wrapT":33648,"magFilter":9729}],
        "materials":[{"extensions":{
            "KHR_materials_ior":{"ior":0},
            "KHR_materials_specular":{"specularColorFactor":[2.37,0.5,1.],"specularTexture":{"index":0,"texCoord":1},"specularColorTexture":{"index":1}},
            "KHR_materials_clearcoat":{"clearcoatFactor":0.4,"clearcoatRoughnessFactor":0.2,"clearcoatTexture":{"index":0},"clearcoatRoughnessTexture":{"index":1,"texCoord":1},"clearcoatNormalTexture":{"index":0,"texCoord":1,"scale":-0.25}}
        }}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"TEXCOORD_0":uv0,"TEXCOORD_1":uv1},"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0
    }));
    let v = decode(&bytes, &ImportLimits::default()).unwrap();
    let s = v.scene();
    assert_eq!(s.images.len(), 1);
    assert_eq!(s.images[0].encoded, png);
    assert_eq!(s.images[0].dimensions, Some([2, 2]));
    assert_eq!(s.textures[0].image, s.textures[1].image);
    assert_ne!(s.textures[0].sampler, s.textures[1].sampler);
    assert_eq!(s.samplers[0].wrap_u, Wrap::Clamp);
    assert_eq!(s.samplers[1].wrap_v, Wrap::Mirror);
    let mat = &s.materials[0];
    let props = mat.gltf.as_ref().unwrap();
    assert_eq!(props.ior, Some(0.));
    assert_eq!(props.specular.as_ref().unwrap().factor, None);
    assert_eq!(
        props.specular.as_ref().unwrap().color_factor,
        Some([2.37, 0.5, 1.])
    );
    assert_eq!(props.clearcoat.as_ref().unwrap().normal_scale, Some(-0.25));
    assert_eq!(mat.textures.len(), 5);
    for (role, index, uv, space) in [
        (TextureRole::SpecularStrength, 0, 1, ColorSpace::Linear),
        (TextureRole::SpecularColor, 1, 0, ColorSpace::Srgb),
        (TextureRole::Clearcoat, 0, 0, ColorSpace::Linear),
        (TextureRole::ClearcoatRoughness, 1, 1, ColorSpace::Linear),
        (TextureRole::ClearcoatNormal, 0, 1, ColorSpace::Linear),
    ] {
        let binding = mat.textures.iter().find(|b| b.role == role).unwrap();
        assert_eq!(
            (binding.texture.index(), binding.uv_set, binding.color_space),
            (index, uv, space)
        );
    }
}

#[test]
fn actual_wolf3d_static_morph_before_skin_matches_independent_three_oracle() {
    let oracle: Value =
        serde_json::from_str(include_str!("fixtures/wolf3d-morph-oracle.json")).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes = std::fs::read(native_asset_path::resolve(&root, oracle["source"].as_str().unwrap())).unwrap();
    let source = decode(&bytes, &ImportLimits::default()).unwrap();
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 8);
    let point3 = |v: &Value| std::array::from_fn::<f64, 3, _>(|i| v[i].as_f64().unwrap());
    let close = |actual: [f64; 3], expected: [f64; 3], eps: f64| {
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() <= eps),
            "{actual:?} != {expected:?}"
        );
    };
    for sample in samples {
        let node = NodeId::new(sample["node"].as_u64().unwrap() as u32);
        let mesh = MeshId::new(sample["mesh"].as_u64().unwrap() as u32);
        let point = sample["point"].as_u64().unwrap() as usize;
        let slot = sample["slot"].as_u64().unwrap() as usize;
        let original = &source.scene().meshes[mesh.index()];
        let prim = original.primitives[0];
        let binding = source.scene().nodes[node.index()]
            .instance
            .as_ref()
            .unwrap()
            .binding
            .unwrap();
        assert_eq!(
            original.morph_slots[slot].name.as_deref(),
            sample["name"].as_str()
        );
        // Actual source defaults are [0,0], not mutated in the imported scene.
        close(
            source.morph_point(node, prim, point).unwrap(),
            point3(&sample["base"]),
            1e-10,
        );
        let mut proposed = source.scene().clone();
        proposed.nodes[node.index()]
            .instance
            .as_mut()
            .unwrap()
            .morph_weights = Some(
            sample["weights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w.as_f64().unwrap())
                .collect(),
        );
        let v = proposed.clone().validate(&Limits::default()).unwrap();
        close(
            v.morph_point(node, prim, point).unwrap(),
            point3(&sample["morphed"]),
            1e-10,
        );
        let worlds = (0..v.scene().nodes.len())
            .map(|i| v.world(NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        close(
            v.deform_point(binding, prim, point, &worlds).unwrap(),
            point3(&sample["world"]),
            1e-8,
        );
        let rotate = sample["rotateNode"].as_u64().unwrap() as usize;
        let (sin, cos) = oracle["poseRotationZRadians"].as_f64().unwrap().sin_cos();
        let r = Affine64([cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 0., 0.]);
        proposed.nodes[rotate].local = proposed.nodes[rotate].local.compose(r);
        let posed = proposed.validate(&Limits::default()).unwrap();
        let posed_worlds = (0..posed.scene().nodes.len())
            .map(|i| posed.world(NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        close(
            v.deform_point(binding, prim, point, &posed_worlds).unwrap(),
            point3(&sample["posed"]),
            1e-8,
        );
    }
}

#[test]
fn static_and_dynamic_morph_streams_preserve_arity_and_instance_weights() {
    fn fixture(animated: bool) -> Vec<u8> {
        let mut f = Fixture::new();
        let pos = f.floats(&[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], "VEC3");
        let normal = f.floats(&[[0., 0., 1.]; 3], "VEC3");
        let tangent = f.floats(&[[1., 0., 0., -1.]; 3], "VEC4");
        let delta = f.floats(&[[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]], "VEC3");
        let normal_delta = f.floats(&[[0., 0., 0.], [0., 1., 0.], [0., 0., 1.]], "VEC3");
        let tangent_delta = f.floats(&[[0., 1., 0.]; 3], "VEC3");
        let mut j = json!({
          "nodes":[{"mesh":0},{"mesh":0,"weights":[-0.25]}],
          "meshes":[{"weights":[0.5],"extras":{"targetNames":["morph"]},"primitives":[
            {"attributes":{"POSITION":pos,"NORMAL":normal,"TANGENT":tangent},"targets":[{"POSITION":delta,"NORMAL":normal_delta,"TANGENT":tangent_delta}]}
          ]}],
          "scenes":[{"nodes":[0,1]}],"scene":0
        });
        if animated {
            let time = f.floats(&[[0.], [1.]], "SCALAR");
            let weights = f.floats(&[[0.], [1.]], "SCALAR");
            j["animations"] = json!([{"samplers":[{"input":time,"output":weights}],"channels":[{"sampler":0,"target":{"node":0,"path":"weights"}}]}]);
        }
        f.glb(j)
    }
    let v = decode(&fixture(false), &ImportLimits::default()).unwrap();
    let s = v.scene();
    assert_eq!(s.meshes[0].morph_slots[0].name.as_deref(), Some("morph"));
    assert_eq!(s.meshes[0].default_morph_weights, Some(vec![0.5]));
    assert_eq!(
        s.nodes[1].instance.as_ref().unwrap().morph_weights,
        Some(vec![-0.25])
    );
    let p = &s.primitives[0];
    let m = &p.morph_targets[0];
    assert_eq!(m.corner_normal_deltas.as_ref().unwrap()[1], [0., 1., 0.]);
    assert_eq!(m.corner_tangent_deltas.as_ref().unwrap()[0], [0., 1., 0.]);
    assert_eq!(p.corner_tangents.as_ref().unwrap()[0][3], -1.);
    assert_eq!(
        v.morph_point(NodeId::new(0), PrimitiveId::new(0), 1)
            .unwrap(),
        [2., 0., 0.]
    );
    assert_eq!(
        v.morph_point(NodeId::new(1), PrimitiveId::new(0), 1)
            .unwrap(),
        [0.5, 0., 0.]
    );
    let dynamic = decode(&fixture(true), &ImportLimits::default()).unwrap();
    assert_eq!(
        dynamic
            .sample_morph_weights(ClipId::new(0), NodeId::new(0), 0.25)
            .unwrap(),
        [0.25]
    );
    assert_eq!(
        dynamic
            .sample_morph_weights(ClipId::new(0), NodeId::new(1), 0.25)
            .unwrap(),
        [-0.25]
    );
    assert_eq!(
        dynamic
            .morph_point_at(ClipId::new(0), NodeId::new(0), PrimitiveId::new(0), 1, 0.25)
            .unwrap(),
        [1.5, 0., 0.]
    );
}

#[test]
fn dynamic_morph_all_modes_and_instance_skinning_match_actual_three_mixer_oracle() {
    let source = include_bytes!("fixtures/dynamic-morph.glb");
    let oracle: Value =
        serde_json::from_str(include_str!("fixtures/dynamic-morph-oracle.json")).unwrap();
    let v = decode(source, &ImportLimits::default()).unwrap();
    let s = v.scene();
    assert_eq!(s.clips.len(), 3);
    assert_eq!(s.meshes[0].morph_slots.len(), 2);
    assert_eq!(s.meshes[0].default_morph_weights, Some(vec![0.1, 0.2]));
    assert_eq!(s.nodes[1].instance.as_ref().unwrap().morph_weights, None);
    assert_eq!(
        s.nodes[2].instance.as_ref().unwrap().morph_weights,
        Some(vec![0.75, -0.25])
    );
    let ChannelValue::MorphWeights(cubic) = &s.clips[2].channels[0].values else {
        panic!("expected typed cubic morph track")
    };
    assert_eq!(cubic.interpolation, Interpolation::CubicSpline);
    assert_eq!(cubic.keys[0].in_tangent, Some(vec![-0.5, 0.25]));
    assert_eq!(
        cubic.keys[0].weights,
        vec![f64::from(0.2f32), f64::from(0.4f32)]
    );
    assert_eq!(
        cubic.keys[0].out_tangent,
        Some(vec![1., f64::from(-0.3f32)])
    );
    assert_eq!(
        cubic.keys[1].in_tangent,
        Some(vec![f64::from(0.6f32), f64::from(0.9f32)])
    );
    let mut posed = s.clone();
    let (sin, cos) = oracle["poseRotationZRadians"].as_f64().unwrap().sin_cos();
    posed.nodes[3].local = posed.nodes[3].local.compose(Affine64([
        cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 0., 0.,
    ]));
    let posed = posed.validate(&Limits::default()).unwrap();
    let worlds = (0..posed.scene().nodes.len())
        .map(|i| posed.world(NodeId::new(i as u32)).unwrap())
        .collect::<Vec<_>>();
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 42);
    let mut max_error = 0.0_f64;
    let mut compare = |actual: &[f64], expected: &Value| {
        let expected = expected.as_array().unwrap();
        assert_eq!(actual.len(), expected.len());
        let delta = actual
            .iter()
            .zip(expected)
            .map(|(v, e)| (v - e.as_f64().unwrap()).abs())
            .fold(0., f64::max);
        max_error = max_error.max(delta);
        assert!(delta <= 2e-6, "{actual:?} != {expected:?}; err {delta}");
    };
    for sample in samples {
        let clip = ClipId::new(sample["clip"].as_u64().unwrap() as u32);
        let node = NodeId::new(sample["node"].as_u64().unwrap() as u32);
        let time = sample["time"].as_f64().unwrap();
        let binding = s.nodes[node.index()]
            .instance
            .as_ref()
            .unwrap()
            .binding
            .unwrap();
        compare(
            &v.sample_morph_weights(clip, node, time).unwrap(),
            &sample["weights"],
        );
        compare(
            &v.morph_point_at(clip, node, PrimitiveId::new(0), 2, time)
                .unwrap(),
            &sample["geometry"],
        );
        compare(
            &v.deform_point_at(clip, binding, PrimitiveId::new(0), 2, time, &worlds)
                .unwrap(),
            &sample["world"],
        );
    }
    eprintln!(
        "42 actual Three.js mixer samples; max scalar/geometry/world absolute error {max_error:.12e}"
    );
    // All dynamic evaluations are read-only; static explicit state retained.
    assert_eq!(
        v.morph_weights(NodeId::new(1)).unwrap(),
        Some(&[0.1, 0.2][..])
    );
    assert_eq!(
        v.morph_weights(NodeId::new(2)).unwrap(),
        Some(&[0.75, -0.25][..])
    );
}

#[test]
fn dynamic_morph_malformed_width_missing_mesh_unknown_target_and_sparse_fail_closed() {
    fn fixture(path: &str, node_index: usize, bad_count: bool, sparse: bool) -> Vec<u8> {
        let mut f = Fixture::new();
        let pos = f.floats(&[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], "VEC3");
        let delta = f.floats(&[[0., 0., 0.]; 3], "VEC3");
        let time = f.floats(&[[0.], [1.]], "SCALAR");
        let out = if bad_count {
            f.floats(&[[0.], [1.], [2.]], "SCALAR")
        } else {
            f.floats(&[[0.], [1.]], "SCALAR")
        };
        if sparse {
            f.accessors[out]["sparse"] = json!({"count":1});
        }
        f.glb(json!({"nodes":[{"mesh":0},{}],"meshes":[{"primitives":[{"attributes":{"POSITION":pos},"targets":[{"POSITION":delta}]}]}],"scenes":[{"nodes":[0,1]}],"animations":[{"samplers":[{"input":time,"output":out}],"channels":[{"sampler":0,"target":{"node":node_index,"path":path}}]}]}))
    }
    assert!(matches!(
        decode(
            &fixture("weights", 0, true, false),
            &ImportLimits::default()
        ),
        Err(ImportError::Malformed {
            reason: "morph animation SCALAR output cardinality mismatch",
            ..
        })
    ));
    assert!(matches!(
        decode(
            &fixture("weights", 1, false, false),
            &ImportLimits::default()
        ),
        Err(ImportError::Malformed {
            reason: "morph weight animation target has no mesh instance",
            ..
        })
    ));
    assert!(matches!(
        decode(&fixture("other", 0, false, false), &ImportLimits::default()),
        Err(ImportError::Unsupported {
            reason: "unsupported animation target property",
            ..
        })
    ));
    assert!(matches!(
        decode(
            &fixture("weights", 0, false, true),
            &ImportLimits::default()
        ),
        Err(ImportError::Decode(m2m_glb::StrictGlbError::Preflight {
            kind: m2m_glb::StrictErrorKind::Malformed,
            detail: "missing sparse indices",
            ..
        }))
    ));
    // Static position deltas alone use 3 morph values. Two dynamic scalar
    // output rows exceed this aggregate budget before the output is decoded.
    let limits = ImportLimits {
        scene: Limits {
            morph_values: 4,
            ..Limits::default()
        },
        ..ImportLimits::default()
    };
    assert!(matches!(
        decode(&fixture("weights", 0, false, false), &limits),
        Err(ImportError::ResourceLimit { .. })
    ));
}

#[test]
fn actual_triangle_fans_and_strips_preserve_corner_attributes_against_three_r187() {
    let oracle: Value =
        serde_json::from_str(include_str!("fixtures/triangle-topology-three-r187.json")).unwrap();
    assert_eq!(oracle["three_revision"], "187");
    for case in oracle["cases"].as_array().unwrap() {
        let mode = case["mode"].as_u64().unwrap();
        let indices = case["indices"].as_array().map(|a| {
            a.iter()
                .map(|i| i.as_u64().unwrap() as u8)
                .collect::<Vec<_>>()
        });
        let expected = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i.as_u64().unwrap() as u32)
            .collect::<Vec<_>>();
        let mut f = Fixture::new();
        let pos = f.floats(
            &[
                [0., 0., 0.],
                [1., 1., 0.],
                [2., 0., 0.],
                [3., 1., 0.],
                [4., 0., 0.],
            ],
            "VEC3",
        );
        let uvs = [[0., 0.], [0.25, 1.], [0.5, 0.], [0.75, 1.], [1., 0.]];
        let uv = f.floats(&uvs, "VEC2");
        let colors = [
            [1., 0., 0., 1.],
            [0., 1., 0., 1.],
            [0., 0., 1., 1.],
            [1., 1., 0., 1.],
            [1., 0., 1., 1.],
        ];
        let col = f.floats(&colors, "VEC4");
        let normal = f.floats(&[[0., 0., 1.]; 5], "VEC3");
        let tangent = f.floats(&[[1., 0., 0., 1.]; 5], "VEC4");
        let mut primitive = json!({"mode":mode,"attributes":{"POSITION":pos,"NORMAL":normal,"TANGENT":tangent,"TEXCOORD_0":uv,"COLOR_0":col}});
        if let Some(indices) = indices {
            primitive["indices"] = json!(f.raw(&indices, indices.len(), "SCALAR", 5121, false));
        }
        let bytes = f.glb(json!({"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0,"meshes":[{"primitives":[primitive]}]}));
        let raw = case["indices"].as_array().map_or_else(
            || (0..5).collect::<Vec<u32>>(),
            |a| a.iter().map(|n| n.as_u64().unwrap() as u32).collect(),
        );
        assert_eq!(
            TriangleTopology::try_from(mode as usize)
                .unwrap()
                .expand(raw, 100)
                .unwrap(),
            expected
        );
        let scene = decode(&bytes, &ImportLimits::default()).unwrap();
        let p = &scene.scene().primitives[0];
        let count = expected.len();
        let mut expected = expected;
        for i in 0..5 {
            if !expected.contains(&i) {
                expected.push(i);
            }
        }
        assert_eq!(p.corner_to_position, expected);
        assert_eq!(p.triangles.len() * 3, count);
        assert_eq!(
            p.unreferenced_corners().collect::<Vec<_>>(),
            (count..expected.len()).collect::<Vec<_>>()
        );
        assert_eq!(
            p.uv_sets[0].corners,
            expected
                .iter()
                .map(|&i| uvs[i as usize].map(f64::from))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            p.color_sets[0].corners,
            expected
                .iter()
                .map(|&i| colors[i as usize].map(f64::from))
                .collect::<Vec<_>>()
        );
        assert!(p
            .corner_normals
            .as_ref()
            .unwrap()
            .iter()
            .all(|n| *n == [0., 0., 1.]));
        assert!(p
            .corner_tangents
            .as_ref()
            .unwrap()
            .iter()
            .all(|n| *n == [1., 0., 0., 1.]));
    }
    assert_eq!(
        TriangleTopology::try_from(1),
        Err(TopologyError::UnsupportedMode)
    );
    assert_eq!(
        TriangleTopology::Strip.expanded_len(2, 100),
        Err(TopologyError::InvalidCount)
    );
    assert_eq!(
        TriangleTopology::Fan.expanded_len(usize::MAX, usize::MAX),
        Err(TopologyError::ResourceLimit)
    );
    assert_eq!(
        TriangleTopology::Strip.expanded_len(5, 8),
        Err(TopologyError::ResourceLimit)
    );
    assert_eq!(
        TriangleTopology::List.expanded_len(4, 100),
        Err(TopologyError::InvalidCount)
    );
}

#[test]
fn unused_source_vertex_preserves_exact_morph_direction_and_position_rows() {
    let mut f = Fixture::new();
    let pos = f.floats(
        &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [3., 5., 7.]],
        "VEC3",
    );
    let n = f.floats(&[[0., 0., 1.]; 4], "VEC3");
    let t = f.floats(&[[1., 0., 0., 1.]; 4], "VEC4");
    let delta_pos = [[0., 0., 0.], [0., 0., 0.], [0., 0., 0.], [0.125, 0.25, 0.5]];
    let delta_normal = [
        [0., 0., 0.],
        [0., 0., 0.],
        [0., 0., 0.],
        [0.25, 0.125, -0.5],
    ];
    let delta_tangent = [
        [0., 0., 0.],
        [0., 0., 0.],
        [0., 0., 0.],
        [0.5, 0.25, -0.125],
    ];
    let dp = f.floats(&delta_pos, "VEC3");
    let dn = f.floats(&delta_normal, "VEC3");
    let dt = f.floats(&delta_tangent, "VEC3");
    let indices = f.raw(&[0, 1, 2], 3, "SCALAR", 5121, false);
    let bytes=f.glb(json!({"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0,"meshes":[{"weights":[0.0],"primitives":[{"attributes":{"POSITION":pos,"NORMAL":n,"TANGENT":t},"indices":indices,"targets":[{"POSITION":dp,"NORMAL":dn,"TANGENT":dt}]}]}]}));
    let decoded = decode(&bytes, &ImportLimits::default()).unwrap();
    let p = &decoded.scene().primitives[0];
    assert_eq!(p.corner_to_position, [0, 1, 2, 3]);
    assert_eq!(p.triangles, [[0, 1, 2]]);
    assert_eq!(p.unreferenced_corners().collect::<Vec<_>>(), [3]);
    let target = &p.morph_targets[0];
    assert_eq!(
        target.position_deltas.as_ref().unwrap(),
        &delta_pos.map(|v| v.map(f64::from))
    );
    assert_eq!(
        target.corner_normal_deltas.as_ref().unwrap(),
        &delta_normal.map(|v| v.map(f64::from))
    );
    assert_eq!(
        target.corner_tangent_deltas.as_ref().unwrap(),
        &delta_tangent.map(|v| v.map(f64::from))
    );
    let mut limits = ImportLimits::default();
    limits.scene.corners = 3;
    assert!(matches!(
        decode(&bytes, &limits),
        Err(ImportError::ResourceLimit { .. })
    ));
}

fn direction_fixture(
    stride: usize,
    compressed: Option<&[u8]>,
    signed: &[i32],
    mutation: Option<&str>,
) -> Vec<u8> {
    let mut f = Fixture::new();
    let positions = f.floats(
        &[
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [0., 1., 1.],
            [1., 1., 1.],
        ],
        "VEC3",
    );
    let indices = f.raw(&[0, 1, 2, 3, 4, 5, 6, 7, 0], 9, "SCALAR", 5121, false);
    let bytes = if stride == 4 {
        signed.iter().map(|x| *x as i8 as u8).collect::<Vec<_>>()
    } else {
        signed
            .iter()
            .flat_map(|x| (*x as i16).to_le_bytes())
            .collect()
    };
    let tangent = f.raw(
        &bytes,
        8,
        "VEC4",
        if stride == 4 { 5120 } else { 5122 },
        true,
    );
    let view = f.accessors[tangent]["bufferView"].as_u64().unwrap() as usize;
    f.views[view]["byteStride"] = json!(stride);
    if let Some(source) = compressed {
        let start = f.bin.len();
        f.bin.extend_from_slice(source);
        f.views[view]["extensions"] = json!({"EXT_meshopt_compression":{"buffer":0,"byteOffset":start,"byteLength":source.len(),"byteStride":stride,"count":8,"mode":"ATTRIBUTES","filter":"OCTAHEDRAL"}});
    }
    let normal = f.accessors.len();
    let mut normal_accessor = f.accessors[tangent].clone();
    normal_accessor["type"] = json!("VEC3");
    f.accessors.push(normal_accessor);
    let mut attrs = json!({"POSITION":positions,"NORMAL":normal,"TANGENT":tangent});
    let mut used = vec!["KHR_mesh_quantization"];
    if compressed.is_some() {
        used.push("EXT_meshopt_compression");
    }
    match mutation {
        Some("undeclared") => used.retain(|v| *v != "KHR_mesh_quantization"),
        Some("quant_position") => attrs["POSITION"] = json!(normal),
        Some("quant_uv") => {
            let uv = f.accessors.len();
            let mut a = f.accessors[normal].clone();
            a["type"] = json!("VEC2");
            f.accessors.push(a);
            attrs["TEXCOORD_0"] = json!(uv);
        }
        Some("unsigned_normal") => {
            f.accessors[normal]["componentType"] = json!(if stride == 4 { 5121 } else { 5123 })
        }
        Some("quant_morph") => {}
        _ => {}
    }
    let mut primitive = json!({"attributes":attrs,"indices":indices});
    if mutation == Some("quant_morph") {
        primitive["targets"] = json!([{"NORMAL":normal}]);
    }
    let required = if mutation == Some("optional_only") {
        used.iter()
            .copied()
            .filter(|v| *v != "KHR_mesh_quantization")
            .collect::<Vec<_>>()
    } else {
        used.clone()
    };
    f.glb(json!({"extensionsUsed":used,"extensionsRequired":required,"meshes":[{"primitives":[primitive]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}))
}

#[test]
fn quantized_base_normals_and_tangents_match_independent_dense_and_oct_streams() {
    for (stride, source, signed) in [
        (
            4usize,
            &[
                160, 1, 63, 255, 0, 0, 4, 254, 254, 169, 209, 199, 233, 1, 3, 255, 0, 0, 254, 169,
                42, 166, 156, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 0, 127, 129,
            ][..],
            &[
                127, 0, 0, -127, -127, 0, 0, 127, 0, 0, 127, -127, 0, 0, -127, 127, 73, 73, 74,
                127, -90, 90, 1, -127, 25, -51, -114, 127, -37, -50, 111, -127,
            ][..],
        ),
        (
            4usize,
            &[
                160, 1, 63, 255, 0, 0, 59, 30, 30, 19, 23, 36, 27, 1, 3, 255, 0, 0, 30, 19, 4, 39,
                18, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 15, 0, 15, 129,
            ][..],
            &[
                127, 0, 0, -127, -127, 0, 0, 127, 0, 0, 127, -127, 0, 0, -127, 127, 73, 73, 73,
                127, -89, 89, 13, -127, 25, -51, -114, 127, -40, -54, 108, -127,
            ][..],
        ),
        (
            8usize,
            &[
                160, 1, 53, 255, 0, 0, 4, 169, 174, 135, 131, 1, 47, 255, 0, 0, 255, 254, 169, 211,
                197, 235, 1, 1, 255, 0, 0, 169, 170, 70, 90, 1, 3, 255, 0, 0, 254, 169, 42, 164,
                156, 0, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 1, 25, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 127, 0, 0, 255, 127, 1, 128,
            ][..],
            &[
                32767, 0, 0, -32767, -32767, 0, 0, 32767, 0, 0, 32767, -32767, 0, 0, -32767, 32767,
                18917, 18917, 18919, 32767, -23170, 23170, 1, -32767, 6553, -13106, -29308, 32767,
                -9830, -13106, 28378, -32767,
            ][..],
        ),
        (
            8usize,
            &[
                160, 1, 53, 255, 0, 0, 4, 169, 174, 75, 197, 1, 63, 255, 0, 0, 29, 16, 14, 9, 11,
                18, 13, 1, 1, 255, 0, 0, 169, 170, 40, 59, 1, 3, 239, 0, 0, 14, 9, 19, 8, 0, 0, 2,
                3, 67, 4, 52, 0, 0, 0, 0, 1, 25, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 7, 0, 0, 255, 7, 1, 128,
            ][..],
            &[
                32767, 0, 0, -32767, -32767, 0, 0, 32767, 0, 0, 32767, -32767, 0, 0, -32767, 32767,
                18909, 18909, 18937, 32767, -23170, 23170, 23, -32767, 6555, -13110, -29306, 32767,
                -9827, -13110, 28377, -32767,
            ][..],
        ),
    ] {
        let limits = ImportLimits::default();
        let dense = decode(&direction_fixture(stride, None, signed, None), &limits).unwrap();
        let oct = decode(
            &direction_fixture(stride, Some(source), signed, None),
            &limits,
        )
        .unwrap();
        let d = &dense.scene().primitives[0];
        let o = &oct.scene().primitives[0];
        assert_eq!(d.positions, o.positions);
        assert_eq!(d.triangles, o.triangles);
        let tol = if stride == 4 {
            1. / 127. + 1e-7
        } else {
            1. / 32767. + 1e-7
        };
        for (a, b) in d
            .corner_normals
            .as_ref()
            .unwrap()
            .iter()
            .zip(o.corner_normals.as_ref().unwrap())
        {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tol));
        }
        for (a, b) in d
            .corner_tangents
            .as_ref()
            .unwrap()
            .iter()
            .zip(o.corner_tangents.as_ref().unwrap())
        {
            assert!(a[..3]
                .iter()
                .zip(&b[..3])
                .all(|(a, b)| (a - b).abs() <= tol));
            assert_eq!(a[3], b[3]);
            assert_eq!(b[3].abs(), 1.);
        }
        for m in [
            "undeclared",
            "optional_only",
            "quant_position",
            "quant_uv",
            "unsigned_normal",
            "quant_morph",
        ] {
            assert!(
                decode(&direction_fixture(stride, None, signed, Some(m)), &limits).is_err(),
                "{m} unexpectedly admitted"
            );
        }
        let mut bad = signed.to_vec();
        bad[3] = 0;
        assert!(
            decode(&direction_fixture(stride, None, &bad, None), &limits)
                .unwrap_err()
                .to_string()
                .contains("handedness")
        );
    }
}
