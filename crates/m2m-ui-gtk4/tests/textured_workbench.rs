use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    import_scene::{ImportedModel, SourceScene},
    remix_core::PrivateClip,
    retarget::NativeRetarget,
    rigging::RiggingDraft,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn actual_textured_fbx_static_fit_bind_export_preserves_pixels_and_uvs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let expected = match &source.source {
        SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::GenericStatic(s)) => s
            .legacy_materials
            .texture_resources
            .as_ref()
            .unwrap()
            .images
            .iter()
            .map(|i| i.bytes.clone())
            .collect::<Vec<_>>(),
        _ => panic!("expected generic static textured source"),
    };
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    assert_eq!(draft.preview.material_parts.len(), 2);
    assert!(draft
        .preview
        .material_parts
        .iter()
        .any(|p| p.material.base_color_texture.is_some()));
    assert!(draft
        .preview
        .vertices
        .iter()
        .any(|v| v.tex_coord != [0.; 2]));
    draft.bind().unwrap();
    let bytes = draft.export_full_skin().unwrap();
    let scene = m2m_glb_scene::decode(&bytes, &Default::default()).unwrap();
    assert_eq!(
        scene
            .scene()
            .images
            .iter()
            .map(|i| i.encoded.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(scene.scene().primitives.len(), 2);
    let restored = SkinnedRig::load_bytes(&bytes, None).unwrap();
    assert_eq!(restored.material_parts.len(), 2);
    assert_eq!(restored.vertices.len(), draft.preview.vertices.len()); // Per-material accessor slices preserve the actual vertex count.
    for p in &restored.material_parts {
        assert!(p.indices.end > p.indices.start);
    }
}
#[test]
fn actual_native_fbx_retarget_preview_materials_and_full_export() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let model = std::fs::read(assets.path("assets/human/variations/base.glb").unwrap()).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    let adjust = m2m_ui_gtk4::display_adjustment::DisplayAdjustment {
        source_id: clip.animation.file.clone(),
        variant_id: None,
        tracking_bone: entry.position_tracking_bone_name.clone(),
        arm_warp: 0.,
        pelvis_scale: 1.,
    };
    let glb = m2m_ui_gtk4::display_export::export(
        &model,
        entry.skeleton_type.key(),
        &[(clip.id.clone(), source, adjust)],
    )
    .unwrap();
    let fbx = m2m_ui_gtk4::fbx_export::encode(&glb, "unity").unwrap();
    let dir = PrivateClip::new(&glb).unwrap();
    let f = dir.path().parent().unwrap().join("source.fbx");
    std::fs::write(&f, &fbx).unwrap();
    let owner = NativeRetarget::open(&assets, &f, &clip).unwrap();
    assert_eq!(owner.target.joint_names.len(), 66);
    assert!(owner
        .target
        .material_parts
        .iter()
        .any(|p| p.material.base_color_texture.is_some()));
    let bake = owner.bake(&assets, &clip).unwrap();
    let full = owner.export_full(&bake).unwrap();
    let scene = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
    let original = m2m_glb_scene::decode(&glb, &Default::default()).unwrap();
    assert_eq!(
        scene.scene().images[0].encoded,
        original.scene().images[0].encoded
    );
    assert_eq!(scene.scene().clips.len(), 1);
    std::fs::remove_file(f).unwrap();
}

#[test]
fn actual_renderer_sampler_transform_and_jpeg_use_shared_checked_source() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        decode_material_image, MaterialSampler, TextureFilter, TextureWrap,
    };
    use serde_json::json;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let jpeg = std::fs::read(repo.join("crates/m2m-scene-render-plan/tests/fixtures/gray.jpg"))
        .unwrap();
    let sampler = MaterialSampler {
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Mirror,
        mag: TextureFilter::Nearest,
        min: TextureFilter::Linear,
        mip: TextureFilter::Nearest,
        use_mips: false,
    };
    let texture = decode_material_image("image/jpeg", &jpeg, sampler).unwrap();
    assert_eq!(texture.sampler, sampler);
    assert_eq!(
        texture.rgba.len(),
        texture.width as usize * texture.height as usize * 4
    );
    assert!(texture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
    let png16 =
        std::fs::read(repo.join("crates/m2m-scene-render-plan/tests/fixtures/16bit.png"))
            .unwrap();
    let display = decode_material_image("image/png", &png16, sampler).unwrap();
    assert_eq!(
        display.rgba.len(),
        display.width as usize * display.height as usize * 4
    );
    let bytes = std::fs::read(repo.join("native-assets/assets/human/variations/base.glb"))
        .unwrap();
    let old = SkinnedRig::load_bytes(&bytes, None).unwrap();
    let old_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let mut doc: serde_json::Value = serde_json::from_slice(&bytes[20..20 + old_len]).unwrap();
    let tex = &mut doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"];
    tex["extensions"] =
        json!({"KHR_texture_transform":{"offset":[0.25,0.5],"scale":[2.,-0.5],"rotation":0.0}});
    doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
    doc["samplers"][0] = json!({"wrapS":33071,"wrapT":33648,"magFilter":9728,"minFilter":9729});
    let mut j = serde_json::to_vec(&doc).unwrap();
    while !j.len().is_multiple_of(4) {
        j.push(b' ')
    }
    let mut result = b"glTF".to_vec();
    result.extend(2u32.to_le_bytes());
    result.extend(((20 + j.len() + bytes.len() - 20 - old_len) as u32).to_le_bytes());
    result.extend((j.len() as u32).to_le_bytes());
    result.extend(b"JSON");
    result.extend(j);
    result.extend(&bytes[20 + old_len..]);
    let scene = m2m_glb_scene::decode(&result, &Default::default()).unwrap();
    assert_eq!(scene.scene().materials[0].textures[0].offset, [0.25, 0.5]);
    assert_eq!(scene.scene().materials[0].textures[0].scale, [2., -0.5]);
    let transformed = SkinnedRig::load_bytes(&result, None).unwrap();
    assert_eq!(
        transformed
            .material
            .base_color_texture
            .as_ref()
            .unwrap()
            .sampler,
        sampler
    );
    for (a, b) in old.vertices.iter().zip(&transformed.vertices) {
        assert_eq!(
            b.tex_coord,
            [
                (f64::from(a.tex_coord[0]) * 2. + 0.25) as f32,
                (f64::from(a.tex_coord[1]) * (-0.5) + 0.5) as f32
            ]
        );
    }
}

#[test]
fn actual_qualified_phong_texture_sampler_fixture_rigs_and_exports() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/fbx-loader/tests/fixtures/fixture-texture-sampling.fbx"),
    )
    .unwrap();
    let expected = match &source.source {
        SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Phong(s)) => s
            .material
            .images
            .iter()
            .map(|i| i.encoded.clone())
            .collect::<Vec<_>>(),
        _ => panic!("expected known ordinary Phong source"),
    };
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    assert!(draft
        .preview
        .material_parts
        .iter()
        .any(|p| p.material.base_color_texture.is_some()));
    draft.bind().unwrap();
    let bytes = draft.export_full_skin().unwrap();
    let scene = m2m_glb_scene::decode(&bytes, &Default::default()).unwrap();
    assert_eq!(
        scene
            .scene()
            .images
            .iter()
            .map(|i| i.encoded.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(scene
        .scene()
        .materials
        .iter()
        .any(|m| !m.textures.is_empty()));
}

#[test]
fn actual_rotated_fbx_texture_preserves_authored_and_derived_uv_samples() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path =
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-textured-skin-mapping.fbx");
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) =
        &native.model.source
    else {
        panic!("expected source skin")
    };
    let source_uv = s.geometry.meshes[0].primitives[0].uvs[0].values.clone();
    let encoded = s
        .legacy_materials
        .as_ref()
        .unwrap()
        .texture_resources
        .as_ref()
        .unwrap()
        .images[0]
        .bytes
        .clone();
    assert_eq!(native.target.vertices.len(), source_uv.len());
    for (v, uv) in native.target.vertices.iter().zip(&source_uv) {
        // Independently simplified actual 90-degree source affine:
        // offset[-0.25,.6875], repeat[2,.5], top-origin Y.
        let expected = [(2. * uv[1] - 0.25) as f32, (0.3125 + 0.5 * uv[0]) as f32];
        assert!(v
            .tex_coord
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 2e-7));
    }
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let full = native.export_full(&bake).unwrap();
    let scene = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
    assert_eq!(scene.scene().images[0].encoded, encoded);
    let prim = &scene.scene().primitives[0];
    assert_eq!(prim.uv_sets.len(), 2);
    assert_eq!(prim.uv_sets[0].corners.len(), source_uv.len());
    let bound = &scene.scene().materials[0].textures[0];
    assert_eq!(bound.uv_set, 1);
    assert_eq!(bound.offset, [0.; 2]);
    assert_eq!(bound.scale, [1.; 2]);
    assert_eq!(bound.rotation, 0.);
    for ((orig, derived), v) in prim.uv_sets[0]
        .corners
        .iter()
        .zip(&prim.uv_sets[1].corners)
        .zip(native.target.vertices.iter())
    {
        let expected = [2. * orig[1] - 0.25, 0.3125 + 0.5 * orig[0]];
        assert!(derived
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 2e-7));
        assert_eq!(*derived, v.tex_coord.map(f64::from));
    }
    for preset in ["unity", "unreal"] {
        let bytes = m2m_ui_gtk4::fbx_export::encode(&full, preset).unwrap();
        let m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(reopened) =
            m2m_fbx_transfer::editor_route::decode_editor_fbx(&bytes).unwrap()
        else {
            panic!("actual FBX roundtrip")
        };
        let r = reopened.legacy_materials.as_ref().unwrap();
        assert_eq!(
            r.texture_resources.as_ref().unwrap().images[0].bytes,
            encoded
        );
        let view = r.texture_views.iter().find(|v| v.slot == "map").unwrap();
        assert_eq!(view.uv_set, 1);
        let texture = &r.texture_resources.as_ref().unwrap().textures[view.texture];
        let uvs = &reopened.geometry.meshes[0].primitives[0].uvs;
        assert_eq!(uvs.len(), 2);
        assert_eq!(uvs[1].values.len(), native.target.vertices.len());
        let (sin, cos) = texture.rotation.sin_cos();
        for ((orig, derived), v) in uvs[0]
            .values
            .iter()
            .zip(&uvs[1].values)
            .zip(&native.target.vertices)
        {
            let expected = [2. * orig[1] - 0.25, 0.3125 + 0.5 * orig[0]];
            let got = [
                texture.repeat[0] * (cos * derived[0] + sin * derived[1]) + texture.offset[0],
                1. - (texture.repeat[1] * (-sin * derived[0] + cos * derived[1])
                    + texture.offset[1]),
            ];
            for i in 0..2 {
                assert!(
                    (got[i] - expected[i]).abs() < 2e-7,
                    "{preset} UV sample {i}"
                );
                assert!((got[i] - f64::from(v.tex_coord[i])).abs() < 2e-7);
            }
        }
    }
}

#[test]
#[ignore = "actual Vulkan rotated FBX textured render witness"]
fn actual_rotated_fbx_gpu_texels_match_independent_affine() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path =
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-textured-skin-mapping.fbx");
    let native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) =
        &native.model.source
    else {
        panic!("actual source skin")
    };
    let source = &s.geometry.meshes[0].primitives[0].uvs[0].values;
    let rig = native.target;
    let pose = rig.skin_matrices(0.);
    let points = rig
        .vertices
        .iter()
        .map(|v| {
            let mut p = [0.; 3];
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w != 0. {
                    let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                    for i in 0..3 {
                        p[i] += w * q[i];
                    }
                }
            }
            p
        })
        .collect::<Vec<_>>();
    assert_eq!(points.len(), 3);
    let center = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f32>() / 3.);
    let a: [f32; 3] = std::array::from_fn(|i| points[1][i] - points[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| points[2][i] - points[0][i]);
    let n = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.1);
    let eye = std::array::from_fn(|i| center[i] + n[i] * 2.7 / len);
    let up = if (n[1] / len).abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, center, up).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut render = |r: SkinnedRig| {
        renderer.load_rig(r).unwrap();
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.capture_frame().unwrap().rgba
    };
    let actual = render(rig.clone());
    let mut reference = rig.clone();
    let mut wrong = rig;
    for ((a, b), uv) in reference
        .vertices
        .iter_mut()
        .zip(&mut wrong.vertices)
        .zip(source)
    {
        let u = uv[0] as f32;
        let v = uv[1] as f32;
        a.tex_coord = [
            (2. * f64::from(v) - 0.25) as f32,
            (0.3125 + 0.5 * f64::from(u)) as f32,
        ];
        b.tex_coord = [u, 1. - v];
    }
    let expected = render(reference);
    let control = render(wrong);
    let changed = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(control.as_chunks::<4>().0)
        .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
        .count();
    assert!(
        changed > 1000,
        "rotated UVs must affect visible GPU pixels, got {changed}"
    );
    assert_eq!(
        actual, expected,
        "actual Vulkan material pixels must equal independent source affine"
    );
    println!("Actual rotated FBX texture: {changed} visible pixels change versus omitted transform; independent reference exact");
}

#[test]
#[ignore = "actual Vulkan source layered FBX and independently evaluated modes"]
fn actual_layered_fbx_gpu_source_and_opaque_modes() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let native =
        NativeRetarget::open(&assets, &fixtures.join("generic-layered-skin.fbx"), &clip).unwrap();
    let ascii =
        NativeRetarget::open(&assets, &fixtures.join("ascii-layered-skin.fbx"), &clip).unwrap();
    let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) =
        &native.model.source
    else {
        panic!("expected real source skin")
    };
    let layers = &s
        .legacy_materials
        .as_ref()
        .unwrap()
        .layered_resources
        .as_ref()
        .unwrap()
        .draws[0]
        .layers;
    let uv = &s.geometry.meshes[0].primitives[0].uvs;
    let rig = native.target;
    assert_eq!(rig.material_parts.len(), 1);
    let mat = &rig.material_parts[0].material;
    assert_eq!(mat.opaque_layers.len(), 1);
    assert_eq!(mat.opaque_layers[0].mode, 4);
    assert_eq!(mat.opaque_layers[0].opacity, 0.35);
    assert_eq!(
        mat.base_color_texture.as_ref().unwrap().rgba,
        mat.opaque_layers[0].texture.rgba
    );
    for (i, v) in rig.vertices.iter().enumerate() {
        for (j, l) in layers.iter().enumerate() {
            let [u, w] = uv[j].values[i].map(|x| f64::from(x as f32));
            let m = l.uv_matrix;
            let expected = [
                (m[0] * u + m[3] * w + m[6]) as f32,
                (1. - (m[1] * u + m[4] * w + m[7])) as f32,
            ];
            assert_eq!(if j == 0 { v.tex_coord } else { v.pbr_uv[j - 1] }, expected);
        }
    }
    let pose = rig.skin_matrices(0.);
    let points = rig
        .vertices
        .iter()
        .map(|v| {
            let mut p = [0.; 3];
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w != 0. {
                    let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                    for i in 0..3 {
                        p[i] += w * q[i];
                    }
                }
            }
            p
        })
        .collect::<Vec<_>>();
    assert_eq!(points.len(), 3);
    let center = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f32>() / 3.);
    let a: [f32; 3] = std::array::from_fn(|i| points[1][i] - points[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| points[2][i] - points[0][i]);
    let n = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.1);
    let eye = std::array::from_fn(|i| center[i] + n[i] * 2.7 / len);
    let up = if (n[1] / len).abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, center, up).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut render = |r: SkinnedRig| {
        renderer.load_rig(r).unwrap();
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.capture_frame().unwrap().rgba
    };

    let actual = render(rig.clone());
    let lambert = NativeRetarget::open(
        &assets,
        &fixtures.join("generic-lambert-layered-skin.fbx"),
        &clip,
    )
    .unwrap()
    .target;
    assert!(lambert.material_parts[0].material.phong.unwrap().lambert);
    let layered_lambert = render(lambert.clone());
    let lambert_eight = NativeRetarget::open(
        &assets,
        &fixtures.join("generic-lambert-layered-eight-skin.fbx"),
        &clip,
    )
    .unwrap()
    .target;
    assert!(
        lambert_eight.material_parts[0]
            .material
            .phong
            .unwrap()
            .lambert
    );
    assert_eq!(
        layered_lambert,
        render(lambert_eight),
        "authored Lambert 2/8-layer equivalence"
    );
    let eight_source = NativeRetarget::open(
        &assets,
        &fixtures.join("generic-layered-eight-skin.fbx"),
        &clip,
    )
    .unwrap();
    assert_eq!(
        eight_source.target.material_parts[0]
            .material
            .opaque_layers
            .len(),
        7
    );
    assert_eq!(
        actual,
        render(eight_source.target),
        "independently authored source eight-layer pixels"
    );
    // Move the real top layer to the eighth source slot; six zero-opacity
    // intermediates must not change a pixel. The last UV travels in the
    // non-PBR tangent lane without applying the skin matrix to it.
    let mut eight = rig.clone();
    let m = &mut eight.material_parts[0].material;
    let last = m.opaque_layers[0].clone();
    let mut neutral = last.clone();
    neutral.opacity = 0.;
    m.opaque_layers = vec![neutral; 6];
    m.opaque_layers.push(last);
    eight.material = m.clone();
    for v in &mut eight.vertices {
        v.tangent = [v.pbr_uv[0][0], v.pbr_uv[0][1], 0., 0.];
    }
    assert_eq!(
        actual,
        render(eight),
        "eighth layer source UV must be untransformed"
    );
    assert_eq!(
        actual,
        render(ascii.target),
        "binary and ASCII source pixels"
    );
    let mut omitted = rig.clone();
    omitted.material.opaque_layers.clear();
    omitted.material_parts[0].material.opaque_layers.clear();
    let control = render(omitted);
    let changed = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(control.as_chunks::<4>().0)
        .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
        .count();
    assert!(
        changed > 1000,
        "missing source layer contribution: {changed}"
    );
    // Independently evaluate all supported modes with two constant sRGB inputs.
    // The reference has no layered shader and receives the CPU linear result as
    // an ordinary diffuse factor, so it checks actual texture decode and blend.
    fn linear(x: u8) -> f32 {
        let v = f32::from(x) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    let bottom = [255, 128, 64, 255];
    let top = [64, 255, 128, 255];
    let b = bottom.map(linear);
    let t = top.map(linear);
    for base_rig in [&rig, &lambert] {
        for mode in [0, 4, 2, 7, 11, 12, 22, 23] {
            let alpha = if matches!(mode, 0 | 4) { 0.35 } else { 1. };
            let mut candidate = base_rig.clone();
            let m = &mut candidate.material_parts[0].material;
            let base = m.base_color_texture.as_mut().unwrap();
            base.width = 1;
            base.height = 1;
            base.rgba = bottom.to_vec();
            let layer = &mut m.opaque_layers[0];
            layer.mode = mode;
            layer.opacity = alpha;
            layer.texture.width = 1;
            layer.texture.height = 1;
            layer.texture.rgba = top.to_vec();
            candidate.material = m.clone();
            let mut reference = candidate.clone();
            let m = &mut reference.material_parts[0].material;
            m.opaque_layers.clear();
            m.base_color_texture.as_mut().unwrap().rgba = vec![255; 4];
            for i in 0..3 {
                let (x, y) = (b[i], t[i]);
                m.base_color_factor[i] *= match mode {
                    0 | 4 => x * (1. - alpha) + y * alpha,
                    2 => x * y,
                    7 => x.min(y),
                    11 => x.max(y),
                    12 => 1. - (1. - x) * (1. - y),
                    22 => (x - y).abs(),
                    23 => x + y - 2. * x * y,
                    _ => unreachable!(),
                };
            }
            reference.material = m.clone();
            let a = render(candidate);
            let b = render(reference);
            let max = a
                .iter()
                .zip(&b)
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap();
            assert!(
                max <= 2,
                "mode {mode} independent linear CPU reference max delta {max}"
            );
        }
    }
    // Actual independently authored binary fixtures contain the same RGB
    // texel but coverage 0, 127 and 255 at the UV centroid. A direct
    // nonlayered linear-color reference uses independent closed form.
    let mut centers = Vec::new();
    for (name, alpha) in [("alpha-straight-a0.fbx", 0u8), ("alpha-straight-a127.fbx", 127), ("alpha-straight-a255.fbx", 255)] {
        let path = fixtures.join("layered-alpha").join(name);
        let source = NativeRetarget::open(&assets, &path, &clip).unwrap();
        let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) = &source.model.source else { panic!("real source skin") };
        let layered = s.legacy_materials.as_ref().unwrap().layered_resources.as_ref().unwrap();
        assert_eq!(layered.draws[0].program.key, "m2m-native-wgsl-straight-alpha-v1");
        assert!(layered.draws[0].varying_alpha_qualified);
        assert!(layered.varying_alpha.as_ref().unwrap().proofs[0].straight_alpha_attested);
        assert_eq!(layered.draws[0].layers.iter().map(|l| l.coverage_from_texture).collect::<Vec<_>>(), vec![false, true]);
        let candidate = source.target;
        let material = &candidate.material_parts[0].material;
        assert!(material.opaque_layers[0].coverage);
        let actual = render(candidate.clone());
        let mut reference = candidate.clone();
        let m = &mut reference.material_parts[0].material;
        m.opaque_layers.clear();
        let tex = m.base_color_texture.as_mut().unwrap();
        tex.width=1; tex.height=1; tex.rgba=vec![255;4];
        let b = [200,60,30].map(linear);
        let t = [0,200,100].map(linear);
        let a = f32::from(alpha)/255.;
        for i in 0..3 {
            m.base_color_factor[i] *= b[i]*(1.-a)+t[i]*a;
        }
        reference.material = m.clone();
        let expected = render(reference);
        let k=(256*512+256)*4;
        let delta = actual[k..k+3].iter().zip(&expected[k..k+3]).map(|(x,y)| x.abs_diff(*y)).max().unwrap();
        assert!(delta <= 4, "{name} sample center delta {delta}: actual {:?} expected {:?}", &actual[k..k+4], &expected[k..k+4]);
        centers.push(actual[k..k+3].to_vec());
        // Whole-image constant coverage control, same real rig and two
        // physical texture roles. Independent direct RGB is the oracle.
        let mut constant = candidate;
        let m = &mut constant.material_parts[0].material;
        let base = m.base_color_texture.as_mut().unwrap();
        base.width=1; base.height=1; base.rgba=vec![200,60,30,255];
        let top = &mut m.opaque_layers[0].texture;
        top.width=1; top.height=1; top.rgba=vec![0,200,100,alpha];
        constant.material=m.clone();
        let got=render(constant);
        assert!(got.iter().zip(&expected).all(|(x,y)| x.abs_diff(*y)<=2), "{name}: full-frame linear straight-alpha oracle");
    }
    assert!(centers[0] != centers[1] && centers[1] != centers[2] && centers[0] != centers[2], "source alpha changes sampled pixels");
    println!("Actual layered binary/ASCII equal; {changed} pixels require top layer; eight native WGSL modes and three actual straight-alpha source fixtures match independent linear diffuse");
}

#[test]
fn actual_layered_fbx_native_retarget_export_preserves_original_source_graph() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    for fixture in [
        "generic-layered-skin.fbx",
        "ascii-layered-skin.fbx",
        "generic-layered-eight-skin.fbx",
        "generic-layered-multimaterial-skin.fbx",
        "generic-lambert-layered-skin.fbx",
        "generic-lambert-layered-eight-skin.fbx",
        "layered-alpha/alpha-straight-a0.fbx",
        "layered-alpha/alpha-straight-a127.fbx",
        "layered-alpha/alpha-straight-a255.fbx",
    ] {
        let path = repo
            .join("crates/m2m-fbx-transfer/tests/fixtures")
            .join(fixture);
        let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();

        let auth = native
            .model
            .layered_fbx()
            .expect("authenticated layered source");
        assert_eq!(auth.source_bytes(), std::fs::read(&path).unwrap());
        native.mapping.report.pairs.clear();
        native.mapping.report.unmapped.clear();
        for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
            let t = native
                .trusted
                .bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(target))
                .unwrap();
            let s = native
                .source_bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(source))
                .unwrap();
            native.mapping.report.pairs.push(Pair {
                target: t as u32,
                source: s as u32,
                pass: Pass::Existing,
            });
        }
        let bake = native.bake(&assets, &clip).unwrap();

        assert!(native.export_full(&bake).unwrap_err().contains("layered"));
        let full = native
            .export_native_fbx(std::slice::from_ref(&bake))
            .unwrap();
        let count = m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap();
        assert_eq!(count, 1);
        let source = std::fs::read(path).unwrap();
        let a = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&source).unwrap();
        let b = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&full).unwrap();
        assert_eq!(b.clips.len(), 1);
        let (a, b) = (a.legacy_materials.unwrap(), b.legacy_materials.unwrap());
        assert_eq!(a.materials.len(), b.materials.len(), "{fixture}: materials");
        assert_eq!(a.mesh_materials, b.mesh_materials, "{fixture}: material assignments");
        assert!(a.texture_resources.is_none() && b.texture_resources.is_none());
        assert!(a.texture_views.is_empty() && b.texture_views.is_empty());
        for (x, y) in a.materials.iter().zip(&b.materials) {
            assert_eq!(serde_json::to_value(x).unwrap(), serde_json::to_value(y).unwrap());
        }
        let a = a.layered_resources.unwrap();
        let b = b.layered_resources.unwrap();
        assert_eq!(a.preview_filter, b.preview_filter);

        // FBX object IDs are file-local: the authenticated writer reassigns
        // them, verifies the exact raw source record at each emitted ID, and
        // independently re-reads the named graph (skin_export.rs). Check
        // a bidirectional mapping here, not numeric equality across files:
        // repeated references must remain repeated; distinct objects must
        // never be merged, even if they have identical properties or bytes.
        type IdMap = std::collections::BTreeMap<i64, i64>;
        #[derive(Default)]
        struct MediaIds {
            forward: IdMap,
            reverse: IdMap,
        }
        impl MediaIds {
            fn record(&mut self, source: i64, emitted: i64, kind: &str, fixture: &str) {
                if let Some(previous) = self.forward.insert(source, emitted) {
                    assert_eq!(previous, emitted, "{fixture}: split {kind} source {source}");
                }
                if let Some(previous) = self.reverse.insert(emitted, source) {
                    assert_eq!(previous, source, "{fixture}: merged {kind} output {emitted}");
                }
            }
        }
        let mut videos = MediaIds::default();
        let mut textures = MediaIds::default();
        assert_eq!(a.images.len(), b.images.len());
        for (x, y) in a.images.iter().zip(&b.images) {
            videos.record(x.video_source_id, y.video_source_id, "Video", fixture);
            assert_eq!(x.bytes, y.bytes);
            assert_eq!(x.sha256, y.sha256);
            assert_eq!(x.mime, y.mime);
            assert_eq!(x.dimensions, y.dimensions);
            // These fixtures already contain their image payloads.
            assert!(x.selected_dependency.is_none() && y.selected_dependency.is_none());
        }
        assert_eq!(videos.forward.len(), a.images.len(), "{fixture}: unique source Videos");
        assert_eq!(videos.reverse.len(), b.images.len(), "{fixture}: unique output Videos");
        assert_eq!(a.varying_alpha.is_some(), b.varying_alpha.is_some());
        if let (Some(x), Some(y)) = (&a.varying_alpha, &b.varying_alpha) {
            assert_eq!(x.proofs.len(), y.proofs.len());
            for (p, q) in x.proofs.iter().zip(&y.proofs) {
                // Coverage proof must refer to the SAME Video as its image
                // row, not just another object containing equal RGBA bytes.
                assert_eq!(p.image, q.image);
                assert_eq!(p.source_id, a.images[p.image].video_source_id);
                assert_eq!(q.source_id, b.images[q.image].video_source_id);
                videos.record(p.source_id, q.source_id, "Video coverage", fixture);
                assert_eq!(
                    (p.dimensions, p.sha256, p.decoded_pixels, p.min_coverage, p.max_coverage, p.flag_provenance),
                    (q.dimensions, q.sha256, q.decoded_pixels, q.min_coverage, q.max_coverage, q.flag_provenance)
                );
                assert!(p.straight_alpha_attested && q.straight_alpha_attested);
            }
        }
        assert_eq!(a.draws.len(), b.draws.len(), "{fixture}: draw count");
        assert!(!a.draws.is_empty());
        for (x, y) in a.draws.iter().zip(&b.draws) {
            assert_eq!(
                (x.material, x.mesh, &x.composite_name, x.varying_alpha_qualified),
                (y.material, y.mesh, &y.composite_name, y.varying_alpha_qualified)
            );
            assert_eq!(
                serde_json::to_value(&x.program).unwrap(),
                serde_json::to_value(&y.program).unwrap()
            );
            assert_eq!(x.layers.len(), y.layers.len(), "{fixture}: layer count");
            for (p, q) in x.layers.iter().zip(&y.layers) {
                textures.record(p.texture_source_id, q.texture_source_id, "Texture", fixture);
                assert_eq!(
                    (p.mode, p.opacity, &p.texture_name, p.image, p.uv_index, &p.uv_name,
                     p.wrap, p.uv_matrix, p.min_mag_filter_unspecified, p.coverage_from_texture),
                    (q.mode, q.opacity, &q.texture_name, q.image, q.uv_index, &q.uv_name,
                     q.wrap, q.uv_matrix, q.min_mag_filter_unspecified, q.coverage_from_texture)
                );
                assert_eq!(
                    videos.forward.get(&a.images[p.image].video_source_id),
                    Some(&b.images[q.image].video_source_id),
                    "{fixture}: Texture -> Video edge"
                );
            }
        }
        assert!(!textures.forward.is_empty());
        assert_eq!(textures.forward.len(), textures.reverse.len());
    }
}

#[test]
#[ignore = "actual Vulkan authored legacy Phong normal AO and specular views"]
fn actual_source_phong_texture_roles_and_vulkan_contributions() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path = repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-phong-roles-skin.fbx");
    let native = NativeRetarget::open(&assets, &path, &clip).unwrap();

    let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) =
        &native.model.source
    else {
        panic!("actual source skin")
    };
    let legacy = s.legacy_materials.as_ref().unwrap();
    let res = legacy.texture_resources.as_ref().unwrap();
    let actual = &native.target.material_parts[0].material;
    let phong = actual.phong.unwrap();
    assert_eq!(
        phong.specular,
        legacy.materials[0].specular.map(|v| v as f32)
    );
    assert_eq!(phong.shininess, legacy.materials[0].shininess as f32);
    assert!(actual.pbr.is_none());
    assert_eq!(res.images.len(), 1);
    assert_eq!(legacy.texture_views.len(), 4);
    for v in &legacy.texture_views {
        let t = &res.textures[v.texture];
        let set = &s.geometry.meshes[0].primitives[0].uvs[v.uv_set as usize];
        let slot = match v.slot {
            "map" => None,
            "normalMap" => Some(1),
            "aoMap" => Some(2),
            "specularMap" => Some(5),
            other => panic!("role {other}"),
        };
        let m = slot.map_or(actual.base_color_texture.as_ref().unwrap(), |i| {
            actual.pbr_maps[i].as_ref().unwrap()
        });
        assert_eq!(m.rgba, actual.base_color_texture.as_ref().unwrap().rgba);
        assert!(t.rotation == 0.);
        for (u, vertex) in set.values.iter().zip(&native.target.vertices) {
            let expected = [
                (u[0] * t.repeat[0] + t.offset[0]) as f32,
                (1. - (u[1] * t.repeat[1] + t.offset[1])) as f32,
            ];
            let got = slot.map_or(vertex.tex_coord, |i| vertex.pbr_uv[i]);
            assert!(got.iter().zip(expected).all(|(a, b)| (a - b).abs() < 2e-7));
        }
    }
    let rig = native.target;
    let pose = rig.skin_matrices(0.);
    let points = rig
        .vertices
        .iter()
        .map(|v| {
            let mut p = [0.; 3];
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w != 0. {
                    let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                    for i in 0..3 {
                        p[i] += w * q[i];
                    }
                }
            }
            p
        })
        .collect::<Vec<_>>();
    assert_eq!(points.len(), 3);
    let center = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f32>() / 3.);
    let a: [f32; 3] = std::array::from_fn(|i| points[1][i] - points[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| points[2][i] - points[0][i]);
    let n = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.1);
    // The source plane has a downward geometric normal after the FBX
    // axis transform, so the prior face-on view was entirely unlit for
    // specular. Observe its lit side along the first light's reflection.
    let light = [-1. / 3f32.sqrt(), 1. / 3f32.sqrt(), 1. / 3f32.sqrt()];
    let mut normal = n.map(|x| x / len);
    let mut dot = normal.iter().zip(light).map(|(a, b)| a * b).sum::<f32>();
    if dot < 0. {
        normal = normal.map(|v| -v);
        dot = -dot;
    }
    let v: [f32; 3] = std::array::from_fn(|i| 2. * normal[i] * dot - light[i]);
    let eye = std::array::from_fn(|i| center[i] + v[i] * 2.7);
    let up = if v[1].abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, center, up).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut render = |r: SkinnedRig| {
        renderer.load_rig(r).unwrap();
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.capture_frame().unwrap().rgba
    };

    let actual = render(rig.clone());
    for (name, slot) in [("normal", 1), ("AO", 2), ("specular", 5)] {
        let mut without = rig.clone();
        // This synthetic source image is not a real normal map. For the
        // specular-only witness isolate the source specular role with the
        // geometric normal on both sides, rather than a zero-light surface.
        let reference = if slot == 5 {
            without.material_parts[0].material.pbr_maps[1] = None;
            without.material = without.material_parts[0].material.clone();
            render(without.clone())
        } else {
            actual.clone()
        };
        without.material_parts[0].material.pbr_maps[slot] = None;
        without.material = without.material_parts[0].material.clone();
        let other = render(without);
        let changed = reference
            .as_chunks::<4>()
            .0
            .iter()
            .zip(other.as_chunks::<4>().0)
            .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
            .count();
        assert!(
            changed > 500,
            "{name} authenticated source map had no visible contribution, changed {changed}"
        );
        println!("Actual authored legacy Phong {name} map changes {changed} pixels");
    }
}

#[test]
#[ignore = "actual Vulkan legacy Phong reference with analytically known corner frame and source role colorspaces"]
fn native_phong_analytic_pixel_matches_three_reference() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, PhongMaterial, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path =
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-lambert-roles-skin.fbx");
    let mut rig = NativeRetarget::open(&assets, &path, &clip).unwrap().target;
    assert!(rig.material_parts[0].material.phong.unwrap().lambert);
    assert_eq!(rig.vertices.len(), 3);
    let points = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    for (v, p) in rig.vertices.iter_mut().zip(points) {
        v.position = p;
        v.normal = [0., 0., 1.];
        v.color = [1.; 4];
        v.joints = [0; 4];
        v.weights = [1., 0., 0., 0.];
        let uv = [(p[0] + 1.) * 0.5, (1. - p[1]) * 0.5];
        v.tex_coord = uv;
        v.pbr_uv = [uv; 6];
        v.tangent = [0.; 4];
    }
    let base = [0.5, 0.4, 0.3];
    let spec = [0.2, 0.3, 0.4];
    let shininess = 12.;
    let normal_bytes = [166, 191, 230, 255];
    let ao = 64.;
    let spec_tex = 128.;
    let m = &mut rig.material_parts[0].material;
    m.base_color_factor = [base[0], base[1], base[2], 1.];
    m.phong = Some(PhongMaterial {
        lambert: false,
        specular: spec,
        shininess,
        emissive: [0.; 3],
        bump_scale: 0.,
    });
    let put = |t: &mut mesh2motion_rust_fork_desktop_wgpu_renderer::MaterialTexture,
               rgba: [u8; 4]| {
        t.width = 1;
        t.height = 1;
        t.rgba = rgba.to_vec();
    };
    put(m.base_color_texture.as_mut().unwrap(), [255; 4]);
    put(m.pbr_maps[1].as_mut().unwrap(), normal_bytes);
    put(m.pbr_maps[2].as_mut().unwrap(), [ao as u8, 255, 255, 255]);
    put(
        m.pbr_maps[5].as_mut().unwrap(),
        [spec_tex as u8, 255, 255, 255],
    );
    rig.material = m.clone();
    let pose = vec![Mat4::identity().to_array(); rig.joint_names.len()];
    let eye = [0., 0., 3.];
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, [0.; 3], [0., 1., 0.]).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 513,
        height: 513,
        max_frames: 1,
    })
    .unwrap();
    let mut lambert_rig = rig.clone();
    lambert_rig.material_parts[0]
        .material
        .phong
        .as_mut()
        .unwrap()
        .lambert = true;
    lambert_rig.material = lambert_rig.material_parts[0].material.clone();
    renderer.load_rig(rig).unwrap();
    renderer.set_pose(pose.clone()).unwrap();
    renderer.set_view_proj(view);
    renderer.set_camera_position(eye).unwrap();
    renderer.set_shadow_strength(0.).unwrap();
    renderer
        .set_floor_grid(FloorGridSettings {
            visible: false,
            ..Default::default()
        })
        .unwrap();
    let frame = renderer.capture_frame().unwrap();
    renderer.load_rig(lambert_rig).unwrap();
    renderer.set_pose(pose).unwrap();
    renderer.set_view_proj(view);
    renderer.set_camera_position(eye).unwrap();
    renderer.set_shadow_strength(0.).unwrap();
    let lambert_frame = renderer.capture_frame().unwrap();
    // At odd-sized framebuffer center, the world-space view direction is
    // exactly +Z. This planar triangle's authored bottom-origin UVs have
    // T=+X, B=+Y; source image pixels are supplied in top-origin GPU storage.
    let normalize = |a: [f64; 3]| {
        let norm = a.iter().map(|x| x * x).sum::<f64>().sqrt();
        a.map(|x| x / norm)
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let n = normalize(
        normal_bytes[..3]
            .try_into()
            .map(|b: [u8; 3]| b.map(|x| f64::from(x) / 255. * 2. - 1.))
            .unwrap(),
    );
    let v = [0., 0., 1.];
    let a = ao / 255.;
    let spec_strength = ((spec_tex / 255. + 0.055) / 1.055f64).powf(2.4);
    let mut lit = [0.; 3];
    for i in 0..3 {
        lit[i] = f64::from(base[i]) * 1.2 * a / std::f64::consts::PI;
    }
    let mut lambert_lit = lit;
    for (l, irr) in [
        (normalize([-2., 2., 2.]), 0.184475 * 10.),
        (normalize([2., 2., -2.]), 0.184475 * 5.),
    ] {
        let h = normalize(std::array::from_fn(|i| l[i] + v[i]));
        let no_l = dot(n, l).clamp(0., 1.);
        let no_h = dot(n, h).clamp(0., 1.);
        let vo_h = dot(v, h).clamp(0., 1.);
        let f = 2f64.powf((-5.55473 * vo_h - 6.98316) * vo_h);
        let d = (f64::from(shininess) * 0.5 + 1.) * no_h.powf(f64::from(shininess))
            / std::f64::consts::PI;
        for i in 0..3 {
            lambert_lit[i] += no_l * irr * f64::from(base[i]) / std::f64::consts::PI;
            let fresnel = f64::from(spec[i]) * (1. - f) + f;
            lit[i] += no_l
                * irr
                * (f64::from(base[i]) / std::f64::consts::PI + fresnel * 0.25 * d * spec_strength);
        }
    }
    let mat = |cols: [[f64; 3]; 3], v: [f64; 3]| {
        std::array::from_fn(|i| cols[0][i] * v[0] + cols[1][i] * v[1] + cols[2][i] * v[2])
    };
    let tone_map = |lit: [f64; 3]| {
        let input = mat(
            [
                [0.59719, 0.07600, 0.02840],
                [0.35458, 0.90834, 0.13383],
                [0.04823, 0.01566, 0.83777],
            ],
            lit.map(|v| v * 2. / 0.6),
        );
        let fit = input.map(|v| {
            (v * (v + 0.0245786) - 0.000090537) / (v * (0.983729 * v + 0.4329510) + 0.238081)
        });
        let rgb = mat(
            [
                [1.60475, -0.10208, -0.00327],
                [-0.53108, 1.10813, -0.07276],
                [-0.07367, -0.00605, 1.07602],
            ],
            fit,
        );
        rgb.map(|x| {
            let v = x.clamp(0., 1.);
            let y = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(0.41666) - 0.055
            };
            (255. * y).round() as u8
        })
    };
    let expected = tone_map(lit);
    let expected_lambert = tone_map(lambert_lit);
    let i = (256 * 513 + 256) * 4;
    let actual = &frame.rgba[i..i + 4];
    assert_eq!(actual[3], 255);
    assert!(
        actual[..3]
            .iter()
            .zip(expected)
            .all(|(&x, y)| x.abs_diff(y) <= 2),
        "actual {actual:?}, independent Three Phong {expected:?}"
    );
    println!("Actual Phong GPU center pixel {actual:?}; independent source shader reference {expected:?}");
    let actual_lambert = &lambert_frame.rgba[i..i + 4];
    assert_eq!(actual_lambert[3], 255);
    assert!(
        actual_lambert[..3]
            .iter()
            .zip(expected_lambert)
            .all(|(&x, y)| x.abs_diff(y) <= 2),
        "actual {actual_lambert:?}, independent Three Lambert {expected_lambert:?}"
    );
    assert_ne!(actual_lambert, actual);
    println!("Actual Lambert GPU center pixel {actual_lambert:?}; independent source shader reference {expected_lambert:?}");
}

#[test]
fn actual_layered_external_native_retarget_embeds_explicit_selected_original_bytes() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();

    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let raw = std::fs::read(fixtures.join("generic-layered-external-skin.fbx")).unwrap();
    let png = std::fs::read(fixtures.join("generic-textured-skin.png")).unwrap();
    let private =
        PrivateClip::new_for_import(&raw, m2m_document::managed_glb::ManagedImportFormat::Fbx)
            .unwrap();
    let companion = private.path().parent().unwrap().join("authored.png");
    assert!(NativeRetarget::open(&assets, private.path(), &clip).is_err());
    std::fs::write(&companion, &png).unwrap();
    let mut native = NativeRetarget::open_selected(
        &assets,
        &[private.path().to_path_buf(), companion.clone()],
        &clip,
    )
    .unwrap();
    let auth = native.model.layered_fbx().unwrap();
    assert_eq!(auth.source_bytes(), raw);
    assert!(auth.dependencies().is_some());
    // Export must consume the immutable admitted selected bytes, not reopen
    // either a source filename or the subsequently removed private companion.
    std::fs::remove_file(companion).unwrap();
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();

    let full = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap(),
        1
    );
    let reopened = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&full).unwrap();
    let layers = reopened
        .legacy_materials
        .unwrap()
        .layered_resources
        .unwrap();
    assert_eq!(layers.images[0].bytes, png);
    assert!(layers.images[0].selected_dependency.is_none());
}

#[test]
fn actual_direct_phong_native_source_export_keeps_all_role_uvs_and_retains_glb_choice() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();

    let path = repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-phong-roles-skin.fbx");
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    let auth = native.model.material_source_fbx().unwrap();
    assert!(!auth.is_layered());
    assert!(native.model.requires_source_fbx());
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();

    let glb = native.export_full(&bake).unwrap();
    assert!(m2m_glb_scene::decode(&glb, &Default::default()).is_ok());
    let full = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap(),
        1
    );
    let source =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&std::fs::read(path).unwrap())
            .unwrap();
    let output = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&full).unwrap();
    let (a, b) = (
        source.legacy_materials.unwrap(),
        output.legacy_materials.unwrap(),
    );
    assert_eq!(a.texture_views.len(), 4);
    assert_eq!(b.texture_views.len(), 4);
    for (x, y) in a.texture_views.iter().zip(&b.texture_views) {
        assert_eq!(
            (x.material, x.slot, x.texture, x.uv_set, x.srgb),
            (y.material, y.slot, y.texture, y.uv_set, y.srgb)
        );
    }
}

#[test]
#[ignore = "actual Vulkan source-authored Phong bump and alpha maps"]
fn actual_source_phong_bump_alpha_gpu_contributions() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path =
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-phong-bump-alpha-skin.fbx");
    let native = NativeRetarget::open(&assets, &path, &clip).unwrap();

    let material = &native.target.material_parts[0].material;
    assert_eq!(material.phong.unwrap().bump_scale, 1.);
    assert!(material.pbr_maps[0].is_some());
    assert!(material.pbr_maps[1].is_none());
    assert!(material.pbr_maps[3].is_some());
    let rig = native.target;
    let pose = rig.skin_matrices(0.);
    let points = rig
        .vertices
        .iter()
        .map(|v| {
            let mut p = [0.; 3];
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w != 0. {
                    let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                    for i in 0..3 {
                        p[i] += w * q[i];
                    }
                }
            }
            p
        })
        .collect::<Vec<_>>();
    assert_eq!(points.len(), 3);
    let center = std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f32>() / 3.);
    let a: [f32; 3] = std::array::from_fn(|i| points[1][i] - points[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| points[2][i] - points[0][i]);
    let n = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.1);
    // The source plane has a downward geometric normal after the FBX
    // axis transform, so the prior face-on view was entirely unlit for
    // specular. Observe its lit side along the first light's reflection.
    let light = [-1. / 3f32.sqrt(), 1. / 3f32.sqrt(), 1. / 3f32.sqrt()];
    let mut normal = n.map(|x| x / len);
    let mut dot = normal.iter().zip(light).map(|(a, b)| a * b).sum::<f32>();
    if dot < 0. {
        normal = normal.map(|v| -v);
        dot = -dot;
    }
    let v: [f32; 3] = std::array::from_fn(|i| 2. * normal[i] * dot - light[i]);
    let eye = std::array::from_fn(|i| center[i] + v[i] * 2.7);
    let up = if v[1].abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, center, up).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut render = |r: SkinnedRig| {
        renderer.load_rig(r).unwrap();
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.capture_frame().unwrap().rgba
    };

    let actual = render(rig.clone());
    let mut no_alpha = rig.clone();
    no_alpha.material_parts[0].material.pbr_maps[3] = None;
    no_alpha.material = no_alpha.material_parts[0].material.clone();
    let solid = render(no_alpha.clone());
    let changed_alpha = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(solid.as_chunks::<4>().0)
        .filter(|(a, b)| b[3] == 255 && a[3] < 250)
        .count();
    assert!(
        changed_alpha > 500,
        "source alpha map had no actual coverage effect: {changed_alpha}"
    );
    let mut no_bump = no_alpha;
    no_bump.material_parts[0].material.pbr_maps[0] = None;
    no_bump.material = no_bump.material_parts[0].material.clone();
    let without = render(no_bump);
    let bump = solid
        .as_chunks::<4>()
        .0
        .iter()
        .zip(without.as_chunks::<4>().0)
        .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
        .count();
    assert!(
        bump > 500,
        "source bump map had no actual shading effect: {bump}"
    );
    println!("Actual direct FBX alpha changes {changed_alpha} coverage pixels, bump changes {bump} shaded pixels");
}

#[test]
#[ignore = "actual Vulkan independently authored displacement source and CPU geometry comparison"]
fn actual_source_phong_displacement_gpu_matches_independent_geometry() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path =
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-phong-displacement-skin.fbx");
    let native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    assert!(native.model.requires_source_fbx());
    assert!(!native.model.can_convert_direct_material_to_glb());
    let rig = native.target;
    assert!(rig.material_parts[0].material.phong.is_some());
    assert!(rig.material_parts[0].material.pbr_maps[4].is_some());
    assert_eq!(rig.vertices.len(), 3);
    let pose = vec![Mat4::identity().to_array(); rig.joint_names.len()];
    let center: [f32; 3] =
        std::array::from_fn(|i| rig.vertices.iter().map(|v| v.position[i]).sum::<f32>() / 3.);
    let n = rig.vertices[0].normal;
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.5);
    let normal = n.map(|v| v / len);
    let along = [0.6, 0.3, 0.6];
    let eye = std::array::from_fn(|i| center[i] + normal[i] * 3.5 + along[i]);
    let up = if normal[1].abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, center, up).unwrap())
        .to_array();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut render = |r: SkinnedRig, shadows: f32| {
        renderer.load_rig(r).unwrap();
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(shadows).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.capture_frame().unwrap().rgba
    };
    let actual = render(rig.clone(), 0.);
    let mut off = rig.clone();
    off.material_parts[0].material.pbr_maps[4] = None;
    off.material = off.material_parts[0].material.clone();
    let undisplaced = render(off.clone(), 0.);
    let changed = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(undisplaced.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 500,
        "Actual variable displacement has no effect: {changed}"
    );
    // Constant 128/255 red channel. GPU vertex texture offset must coincide
    // with an independent explicit CPU normal displacement at identity skin.
    // Keep green, blue and alpha distinct to prove use of the red channel.
    let mut constant = rig.clone();
    let tex = constant.material_parts[0].material.pbr_maps[4]
        .as_mut()
        .unwrap();
    tex.width = 1;
    tex.height = 1;
    tex.rgba = vec![128, 13, 245, 255];
    constant.material = constant.material_parts[0].material.clone();
    let displaced = render(constant.clone(), 0.);
    for v in &mut off.vertices {
        let nlen = v.normal.iter().map(|n| n * n).sum::<f32>().sqrt();
        assert!(nlen > 0.5);
        for i in 0..3 {
            v.position[i] += (v.normal[i] / nlen) * (128. / 255.);
        }
    }
    let reference = render(off, 0.);
    let different = displaced
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 1))
        .count();
    assert!(
        different < 16,
        "Vertex texture offset differs from independent explicit geometry at {different} pixels"
    );
    // Run the same displaced source through the actual shadow-enabled draw
    // path as well, retaining a proof of shader and resource validation.
    let shadow = render(constant, 1.);
    assert_eq!(shadow.len(), displaced.len());
    println!("Actual authored displacement changes {changed} pixels; explicit CPU geometry differing pixels={different}");
}

#[test]
fn actual_nonordinary_native_named_material_preview_and_export() {
    use m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin;
    use m2m_retarget_map::{Pair, Pass};
    use m2m_ui_gtk4::native_materials::SurfacePlan;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    for (file, layers) in [
        ("nonordinary-total-one-roles.fbx", 0usize),
        ("nonordinary-additive-roles.fbx", 0),
        ("nonordinary-dual-roles.fbx", 0),
        ("nonordinary-blend-roles.fbx", 0),
        ("nonordinary-total-one-layered.fbx", 2),
        ("nonordinary-total-one-eight.fbx", 8),
        ("nonordinary-total-one-bump-alpha.fbx", 0),
        ("nonordinary-dual-displacement.fbx", 0),
    ] {
        let path = repo
            .join("crates/m2m-fbx-transfer/tests/fixtures")
            .join(file);
        let source = std::fs::read(&path).unwrap();
        let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
        let auth = native.model.nonordinary_fbx().unwrap();
        assert_eq!(auth.source_bytes(), source);
        let surfaces = SurfacePlan::nonordinary_surfaces(&native.model).unwrap();
        assert_eq!(surfaces.len(), 1);
        let s = &surfaces[0];
        assert_eq!(s.role_uv.len(), s.base_uv.len());
        assert_eq!(s.material.opaque_layers.len(), layers.saturating_sub(1));
        assert_eq!(s.last_layer_uv.is_some(), layers == 8);
        if layers == 0 {
            let slots = if file.contains("bump-alpha") {
                vec![0, 2, 3, 5]
            } else if file.contains("displacement") {
                vec![2, 4, 5]
            } else {
                vec![1, 2, 5]
            };
            for slot in slots {
                assert!(s.material.pbr_maps[slot].is_some());
                assert!(s.role_uv.iter().any(|u| u[slot] != [0.; 2]));
            }
        }
        native.mapping.report.pairs.clear();
        native.mapping.report.unmapped.clear();
        for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
            let t = native
                .trusted
                .bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(target))
                .unwrap();
            let s = native
                .source_bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(source))
                .unwrap();
            native.mapping.report.pairs.push(Pair {
                target: t as u32,
                source: s as u32,
                pass: Pass::Existing,
            });
        }
        let bake = native.bake(&assets, &clip).unwrap();
        assert!(native
            .export_full(&bake)
            .unwrap_err()
            .contains("nonordinary"));
        let full = native
            .export_native_fbx(std::slice::from_ref(&bake))
            .unwrap();
        assert_eq!(
            m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap(),
            1
        );
        let a = decode_unassociated_nonordinary_skin(&source).unwrap();
        let b = decode_unassociated_nonordinary_skin(&full).unwrap();
        assert_eq!(a.bindings[0].deformation, b.bindings[0].deformation);
        let (a, b) = (a.legacy_materials.unwrap(), b.legacy_materials.unwrap());
        assert_eq!(a.texture_views.len(), b.texture_views.len());
        if layers > 0 {
            assert_eq!(
                a.layered_resources.unwrap().draws[0].layers.len(),
                b.layered_resources.unwrap().draws[0].layers.len()
            );
        }
    }
}

#[test]
fn actual_nonordinary_selected_external_payload_retained_and_exported() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let raw = std::fs::read(fixtures.join("nonordinary-external-refuse.fbx")).unwrap();
    let png = std::fs::read(fixtures.join("generic-textured-skin.png")).unwrap();
    let private =
        PrivateClip::new_for_import(&raw, m2m_document::managed_glb::ManagedImportFormat::Fbx)
            .unwrap();
    assert!(NativeRetarget::open(&assets, private.path(), &clip)
        .err()
        .unwrap()
        .contains("explicit local dependency selection"));
    let wrong = private.path().parent().unwrap().join("unrelated.png");
    std::fs::write(&wrong, &png).unwrap();
    assert!(NativeRetarget::open_selected(
        &assets,
        &[private.path().to_path_buf(), wrong.clone()],
        &clip
    )
    .is_err());
    std::fs::remove_file(wrong).unwrap();
    let companion = private.path().parent().unwrap().join("authored.png");
    std::fs::write(&companion, &png).unwrap();
    let mut native = NativeRetarget::open_selected(
        &assets,
        &[private.path().to_path_buf(), companion.clone()],
        &clip,
    )
    .unwrap();
    let auth = native.model.nonordinary_fbx().unwrap();
    assert_eq!(auth.source_bytes(), raw);
    assert!(auth.dependencies().is_some());
    std::fs::remove_file(companion).unwrap();
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let full = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap(),
        1
    );
    let reopened =
        m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin(&full).unwrap();
    let resources = reopened
        .legacy_materials
        .unwrap()
        .texture_resources
        .unwrap();
    assert_eq!(resources.images[0].bytes, png);
    assert!(resources.images[0].selected_dependency.is_none());
}

#[test]
fn actual_lambert_static_and_rigged_source_material_authority() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let src = ImportedModel::open(&fixtures.join("generic-lambert-static.fbx")).unwrap();
    let draft = RiggingDraft::prepare(&assets, src, SkeletonType::Human).unwrap();
    assert!(draft
        .preview
        .material_parts
        .iter()
        .all(|p| p.material.phong.is_some_and(|p| p.lambert)));
    for file in [
        "generic-lambert-diffuse-skin.fbx",
        "generic-lambert-roles-skin.fbx",
        "generic-lambert-untextured-skin.fbx",
    ] {
        let path = fixtures.join(file);
        let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
        assert!(native
            .target
            .material_parts
            .iter()
            .all(|p| p.material.phong.is_some_and(|p| p.lambert)));
        assert!(native.model.requires_source_fbx());
        native.mapping.report.pairs.clear();
        native.mapping.report.unmapped.clear();
        for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
            let t = native
                .trusted
                .bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(target))
                .unwrap();
            let s = native
                .source_bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(source))
                .unwrap();
            native.mapping.report.pairs.push(Pair {
                target: t as u32,
                source: s as u32,
                pass: Pass::Existing,
            });
        }
        let bake = native.bake(&assets, &clip).unwrap();
        let full = native
            .export_native_fbx(std::slice::from_ref(&bake))
            .unwrap();
        let reopened = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(&full).unwrap();
        assert!(reopened.legacy_materials.unwrap().materials[0].lambert);
        assert_eq!(
            m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&full, 1).unwrap(),
            1
        );
        if file.contains("roles") {
            assert!(native.export_full(&bake).is_err());
        } else {
            let glb = native.export_full(&bake).unwrap();
            assert!(m2m_glb_scene::decode(&glb, &Default::default()).is_ok());
        }
    }
}

#[test]
fn actual_static_geometric_and_reflected_attachment_match_independent_blender_world_uvs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("static-geometry-attachments.json")).unwrap(),
    )
    .unwrap();
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    for file in [
        "generic-static-geometric-attachment.fbx",
        "generic-static-reflected-attachment.fbx",
    ] {
        let model = ImportedModel::open(&fixtures.join(file)).unwrap();
        let geometry = model.geometry_preview().unwrap();
        let expected = oracle[file]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut positions = geometry.positions.clone();
        let mut expected_positions = expected
            .iter()
            .map(|r| [r[0], r[1], r[2]])
            .collect::<Vec<_>>();
        let order = |a: &[f64; 3], b: &[f64; 3]| {
            a[0].total_cmp(&b[0])
                .then(a[1].total_cmp(&b[1]))
                .then(a[2].total_cmp(&b[2]))
        };
        positions.sort_by(order);
        expected_positions.sort_by(order);
        assert_eq!(positions.len(), expected_positions.len());
        // Match unordered corners with tolerance rather than assume order at
        // coincident coordinate seams after an independent float transform.
        for p in &positions {
            let nearest = expected_positions
                .iter()
                .map(|q| {
                    p.iter()
                        .zip(q)
                        .map(|(x, y)| (x - y).abs())
                        .fold(0., f64::max)
                })
                .fold(f64::INFINITY, f64::min);
            assert!(
                nearest < 2e-5,
                "{file} actual {p:?} expected {expected_positions:?}, nearest={nearest}"
            );
        }
        let mut observed = geometry.positions.clone();
        for p in &expected_positions {
            let (idx, near) = observed
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    (
                        i,
                        p.iter()
                            .zip(q)
                            .map(|(x, y)| (x - y).abs())
                            .fold(0., f64::max),
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(near < 2e-5);
            observed.remove(idx);
        }
        assert!(observed.is_empty());
        // Winding and transformed normals agree after reflection: actual
        // native mesh geometry must not merely show a two-sided workaround.
        for t in geometry.triangles.iter() {
            let [a, b, c] = t.map(|i| geometry.positions[i as usize]);
            let (u, v): ([f64; 3], [f64; 3]) = (
                std::array::from_fn(|i| b[i] - a[i]),
                std::array::from_fn(|i| c[i] - a[i]),
            );
            let cross = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            assert!(cross.iter().map(|v| v * v).sum::<f64>() > 1e-8);
            for &i in t {
                let n = geometry.normals[i as usize];
                assert!(
                    cross.iter().zip(n).map(|(a, b)| a * b).sum::<f64>() > 0.,
                    "{file} flipped source face"
                );
            }
        }
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        assert_eq!(draft.preview.material_parts.len(), 2);
        let textured = draft
            .preview
            .material_parts
            .iter()
            .find(|p| p.material.base_color_texture.is_some())
            .unwrap();
        let uv_bounds = textured.indices.clone();
        for i in uv_bounds {
            let p = geometry.positions[i];
            let [u, v] = draft.preview.vertices[i].tex_coord.map(f64::from);
            assert!(
                expected
                    .iter()
                    .any(|r| p.iter().zip(&r[..3]).all(|(a, b)| (a - b).abs() < 2e-5)
                        && (u - r[3]).abs() < 2e-5
                        && (1. - v - r[4]).abs() < 2e-5),
                "{file} texture corner misassociated: {p:?} {u} {v}"
            );
        }
        draft.bind().unwrap();
        let full = draft.export_full_skin().unwrap();
        let s = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
        assert_eq!(s.scene().primitives.len(), 2);
    }
}

#[test]
fn actual_static_layered_lambert_is_admitted_for_rigging_preview() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-lambert-layered.fbx"),
    )
    .unwrap();
    assert_eq!(source.stats.skins, 0);
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    assert_eq!(draft.preview.material_parts.len(), 1);
    let m = &draft.preview.material_parts[0].material;
    assert!(m.phong.unwrap().lambert);
    assert_eq!(m.opaque_layers.len(), 1);
    assert!(m.base_color_texture.is_some());
    draft.bind().unwrap();
    assert!(draft.export_full_skin().unwrap_err().contains("layered"));
}

#[test]
fn actual_reflected_glb_flattens_corner_colors_uv_tangent_handedness_together() {
    use serde_json::json;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let mut bin = Vec::<u8>::new();
    let mut views = Vec::new();
    let mut acc = Vec::new();
    let mut add = |values: &[f32], kind: &str| {
        let start = bin.len();
        for v in values {
            bin.extend(v.to_le_bytes());
        }
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":start,"byteLength":bin.len()-start}));
        let idx = acc.len();
        acc.push(json!({"bufferView":view,"componentType":5126,"count":3,"type":kind}));
        idx
    };
    let p = add(&[0., 0., 0., 1., 0., 0., 0., 1., 0.], "VEC3");
    let n = add(&[0., 0., 1., 0., 0., 1., 0., 0., 1.], "VEC3");
    let uv = add(&[0., 0., 1., 0., 0., 1.], "VEC2");
    let tan = add(&[1., 0., 0., 1., 1., 0., 0., 1., 1., 0., 0., 1.], "VEC4");
    let color = add(&[1., 0., 0., 1., 0., 1., 0., 1., 0., 0., 1., 1.], "VEC4");
    acc[p]["min"] = json!([0., 0., 0.]);
    acc[p]["max"] = json!([1., 1., 0.]);
    let root = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Mirror","mesh":0,"scale":[-1.,1.,1.]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":p,"NORMAL":n,"TEXCOORD_0":uv,"TANGENT":tan,"COLOR_0":color},"mode":4,"material":0}]}],
        "materials":[{"name":"Source"}],"accessors":acc,"bufferViews":views,"buffers":[{"byteLength":bin.len()}]});
    let mut j = serde_json::to_vec(&root).unwrap();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let mut bytes = Vec::new();
    bytes.extend(b"glTF");
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(((12 + 8 + j.len() + 8 + bin.len()) as u32).to_le_bytes());
    bytes.extend((j.len() as u32).to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(j);
    bytes.extend((bin.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(bin);
    let private = PrivateClip::new(&bytes).unwrap();
    let source = ImportedModel::open(private.path()).unwrap();
    let geo = source.geometry_preview().unwrap();
    assert_eq!(geo.positions, [[0., 0., 0.], [0., 1., 0.], [-1., 0., 0.]]);
    assert!(geo.normals.iter().all(|n| *n == [0., 0., 1.]));
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    assert_eq!(
        draft
            .preview
            .vertices
            .iter()
            .map(|v| v.color)
            .collect::<Vec<_>>(),
        [[1., 0., 0., 1.], [0., 0., 1., 1.], [0., 1., 0., 1.]]
    );
    assert!(draft
        .preview
        .vertices
        .iter()
        .all(|v| v.tangent == [-1., 0., 0., -1.]));
    draft.bind().unwrap();
    let export = draft.export_full_skin().unwrap();
    let scene = m2m_glb_scene::decode(&export, &Default::default()).unwrap();
    let p = &scene.scene().primitives[0];
    assert_eq!(p.uv_sets[0].corners, [[0., 0.], [0., 1.], [1., 0.]]);
    assert_eq!(
        p.color_sets[0].corners,
        [[1., 0., 0., 1.], [0., 0., 1., 1.], [0., 1., 0., 1.]]
    );
    assert!(p
        .corner_tangents
        .as_ref()
        .unwrap()
        .iter()
        .all(|t| t[3] == -1.));
}

#[test]
fn actual_glb_triangle_fans_and_strips_rig_bind_and_export_canonical_triangles() {
    use serde_json::json;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    // Five source positions; each authored source attribute is distinct.
    let points = [
        [0., 0., 0.],
        [1., 0., 0.],
        [0.8, 1., 0.],
        [-0.2, 1.3, 0.],
        [-1., 0.5, 0.],
    ];
    let uvs = [[0.5, 0.], [1., 0.], [0.9, 0.8], [0.4, 1.], [0., 0.4]];
    let colors = [
        [1., 0., 0., 1.],
        [0., 1., 0., 1.],
        [0., 0., 1., 1.],
        [1., 1., 0., 1.],
        [1., 0., 1., 1.],
    ];
    for (mode, indexed, expected) in [
        (5, false, vec![0, 1, 2, 3, 2, 1, 2, 3, 4]),
        (6, true, vec![0, 1, 2, 0, 2, 3, 0, 3, 4]),
    ] {
        let mut bin = Vec::<u8>::new();
        let mut views = Vec::new();
        let mut acc = Vec::new();
        let mut add = |values: &[f32], kind: &str| {
            let at = bin.len();
            for v in values {
                bin.extend(v.to_le_bytes());
            }
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":at,"byteLength":bin.len()-at}));
            let i = acc.len();
            acc.push(json!({"bufferView":view,"componentType":5126,"count":5,"type":kind}));
            i
        };
        let pos = add(points.as_flattened(), "VEC3");
        let n = add([[0., 0., 1.]; 5].as_flattened(), "VEC3");
        let uv = add(uvs.as_flattened(), "VEC2");
        let col = add(colors.as_flattened(), "VEC4");
        acc[pos]["min"] = json!([-1., 0., 0.]);
        acc[pos]["max"] = json!([1., 1.3, 0.]);
        let mut primitive = json!({"mode":mode,"attributes":{"POSITION":pos,"NORMAL":n,"TEXCOORD_0":uv,"COLOR_0":col},"material":0});
        if indexed {
            let start = bin.len();
            bin.extend([0, 1, 2, 3, 4]);
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":start,"byteLength":5}));
            primitive["indices"] = json!(acc.len());
            acc.push(json!({"bufferView":view,"componentType":5121,"count":5,"type":"SCALAR"}));
        }
        let root = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Surface","mesh":0}],"meshes":[{"primitives":[primitive]}],
            "materials":[{"name":"Authored"}],"accessors":acc,"bufferViews":views,"buffers":[{"byteLength":bin.len()}]});
        let mut j = serde_json::to_vec(&root).unwrap();
        while !j.len().is_multiple_of(4) {
            j.push(b' ');
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut bytes = Vec::new();
        bytes.extend(b"glTF");
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(((12 + 8 + j.len() + 8 + bin.len()) as u32).to_le_bytes());
        bytes.extend((j.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(j);
        bytes.extend((bin.len() as u32).to_le_bytes());
        bytes.extend(b"BIN\0");
        bytes.extend(bin);
        let private = PrivateClip::new(&bytes).unwrap();
        let model = ImportedModel::open(private.path()).unwrap();
        let geo = model.geometry_preview().unwrap();
        assert_eq!(
            geo.positions,
            expected
                .iter()
                .map(|&i| points[i].map(f64::from))
                .collect::<Vec<_>>()
        );
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        assert_eq!(
            draft
                .preview
                .vertices
                .iter()
                .map(|v| v.color)
                .collect::<Vec<_>>(),
            expected.iter().map(|&i| colors[i]).collect::<Vec<_>>()
        );
        draft.bind().unwrap();
        let export = draft.export_full_skin().unwrap();
        let decoded = m2m_glb_scene::decode(&export, &Default::default()).unwrap();
        let p = &decoded.scene().primitives[0];
        assert_eq!(p.triangles.len(), 3);
        assert_eq!(
            p.uv_sets[0].corners,
            expected
                .iter()
                .map(|&i| uvs[i].map(f64::from))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            p.color_sets[0].corners,
            expected
                .iter()
                .map(|&i| colors[i].map(f64::from))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn actual_unreferenced_gltf_vertices_rig_export_with_separate_material_index_ranges() {
    use serde_json::json;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    // Five source positions; each authored source attribute is distinct.
    let points = [
        [0., 0., 0.],
        [1., 0., 0.],
        [0.8, 1., 0.],
        [-0.2, 1.3, 0.],
        [-1., 0.5, 0.],
    ];
    let uvs = [[0.5, 0.], [1., 0.], [0.9, 0.8], [0.4, 1.], [0., 0.4]];
    let colors = [
        [1., 0., 0., 1.],
        [0., 1., 0., 1.],
        [0., 0., 1., 1.],
        [1., 1., 0., 1.],
        [1., 0., 1., 1.],
    ];
    {
        let mode = 6;
        let expected = [0usize, 1, 2, 3, 4, 2, 3, 4, 0, 1];
        let mut bin = Vec::<u8>::new();
        let mut views = Vec::new();
        let mut acc = Vec::new();
        let mut add = |values: &[f32], kind: &str| {
            let at = bin.len();
            for v in values {
                bin.extend(v.to_le_bytes());
            }
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":at,"byteLength":bin.len()-at}));
            let i = acc.len();
            acc.push(json!({"bufferView":view,"componentType":5126,"count":5,"type":kind}));
            i
        };
        let pos = add(points.as_flattened(), "VEC3");
        let n = add([[0., 0., 1.]; 5].as_flattened(), "VEC3");
        let uv = add(uvs.as_flattened(), "VEC2");
        let col = add(colors.as_flattened(), "VEC4");
        acc[pos]["min"] = json!([-1., 0., 0.]);
        acc[pos]["max"] = json!([1., 1.3, 0.]);
        let mut primitive = json!({"mode":mode,"attributes":{"POSITION":pos,"NORMAL":n,"TEXCOORD_0":uv,"COLOR_0":col},"material":0});
        let mut second = primitive.clone();
        second["material"] = json!(1);
        for (prim, ids) in [(&mut primitive, [0u8, 1, 2]), (&mut second, [2u8, 3, 4])] {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let start = bin.len();
            bin.extend(ids);
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":start,"byteLength":3}));
            prim["indices"] = json!(acc.len());
            acc.push(json!({"bufferView":view,"componentType":5121,"count":3,"type":"SCALAR"}));
        }
        let root = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Surface","mesh":0}],"meshes":[{"primitives":[primitive,second]}],
            "materials":[{"name":"First"},{"name":"Second"}],"accessors":acc,"bufferViews":views,"buffers":[{"byteLength":bin.len()}]});
        let mut j = serde_json::to_vec(&root).unwrap();
        while !j.len().is_multiple_of(4) {
            j.push(b' ');
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut bytes = Vec::new();
        bytes.extend(b"glTF");
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(((12 + 8 + j.len() + 8 + bin.len()) as u32).to_le_bytes());
        bytes.extend((j.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(j);
        bytes.extend((bin.len() as u32).to_le_bytes());
        bytes.extend(b"BIN\0");
        bytes.extend(bin);
        let private = PrivateClip::new(&bytes).unwrap();
        let model = ImportedModel::open(private.path()).unwrap();
        let geo = model.geometry_preview().unwrap();
        assert_eq!(
            geo.positions,
            expected
                .iter()
                .map(|&i| points[i].map(f64::from))
                .collect::<Vec<_>>()
        );
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        assert_eq!(
            draft
                .preview
                .vertices
                .iter()
                .map(|v| v.color)
                .collect::<Vec<_>>(),
            expected.iter().map(|&i| colors[i]).collect::<Vec<_>>()
        );
        draft.bind().unwrap();
        let export = draft.export_full_skin().unwrap();
        let decoded = m2m_glb_scene::decode(&export, &Default::default()).unwrap();
        assert_eq!(decoded.scene().primitives.len(), 2);
        assert_eq!(draft.preview.indices, [0, 1, 2, 5, 6, 7]);
        assert_eq!(draft.preview.material_parts[0].indices, 0..3);
        assert_eq!(draft.preview.material_parts[1].indices, 3..6);
        for (i, p) in decoded.scene().primitives.iter().enumerate() {
            assert_eq!(p.triangles, [[0, 1, 2]]);
            assert_eq!(p.unreferenced_corners().collect::<Vec<_>>(), [3, 4]);
            let rows = &expected[i * 5..i * 5 + 5];
            assert_eq!(
                p.positions,
                rows.iter()
                    .map(|&j| points[j].map(f64::from))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                p.uv_sets[0].corners,
                rows.iter()
                    .map(|&j| uvs[j].map(f64::from))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                p.color_sets[0].corners,
                rows.iter()
                    .map(|&j| colors[j].map(f64::from))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                decoded.scene().materials[p.material.unwrap().index()].name,
                if i == 0 { "First" } else { "Second" }
            );
        }
    }
}

#[test]
fn actual_left_handed_static_source_axes_match_independent_blender_and_analytic_world_uvs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("static-left-handed-oracle.json")).unwrap(),
    )
    .unwrap();
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    for file in [
        "generic-static-left-x.fbx",
        "generic-static-left-z.fbx",
        "generic-static-left-xz.fbx",
        "generic-static-left-local-reflected.fbx",
    ] {
        let model = ImportedModel::open(&fixtures.join(file)).unwrap();
        let geometry = model.geometry_preview().unwrap();
        let expected = oracle[file]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut positions = geometry.positions.clone();
        let mut expected_positions = expected
            .iter()
            .map(|r| [r[0], r[1], r[2]])
            .collect::<Vec<_>>();
        let order = |a: &[f64; 3], b: &[f64; 3]| {
            a[0].total_cmp(&b[0])
                .then(a[1].total_cmp(&b[1]))
                .then(a[2].total_cmp(&b[2]))
        };
        positions.sort_by(order);
        expected_positions.sort_by(order);
        assert_eq!(positions.len(), expected_positions.len());
        // Match unordered corners with tolerance rather than assume order at
        // coincident coordinate seams after an independent float transform.
        for p in &positions {
            let nearest = expected_positions
                .iter()
                .map(|q| {
                    p.iter()
                        .zip(q)
                        .map(|(x, y)| (x - y).abs())
                        .fold(0., f64::max)
                })
                .fold(f64::INFINITY, f64::min);
            assert!(
                nearest < 2e-5,
                "{file} actual {p:?} expected {expected_positions:?}, nearest={nearest}"
            );
        }
        let mut observed = geometry.positions.clone();
        for p in &expected_positions {
            let (idx, near) = observed
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    (
                        i,
                        p.iter()
                            .zip(q)
                            .map(|(x, y)| (x - y).abs())
                            .fold(0., f64::max),
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(near < 2e-5);
            observed.remove(idx);
        }
        assert!(observed.is_empty());
        // Winding and transformed normals agree after reflection: actual
        // native mesh geometry must not merely show a two-sided workaround.
        for t in geometry.triangles.iter() {
            let [a, b, c] = t.map(|i| geometry.positions[i as usize]);
            let (u, v): ([f64; 3], [f64; 3]) = (
                std::array::from_fn(|i| b[i] - a[i]),
                std::array::from_fn(|i| c[i] - a[i]),
            );
            let cross = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            assert!(cross.iter().map(|v| v * v).sum::<f64>() > 1e-8);
            for &i in t {
                let n = geometry.normals[i as usize];
                assert!(
                    cross.iter().zip(n).map(|(a, b)| a * b).sum::<f64>() > 0.,
                    "{file} flipped source face"
                );
            }
        }
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        assert_eq!(draft.preview.material_parts.len(), 2);
        let textured = draft
            .preview
            .material_parts
            .iter()
            .find(|p| p.material.base_color_texture.is_some())
            .unwrap();
        let uv_bounds = textured.indices.clone();
        for i in uv_bounds {
            let p = geometry.positions[i];
            let [u, v] = draft.preview.vertices[i].tex_coord.map(f64::from);
            assert!(
                expected
                    .iter()
                    .any(|r| p.iter().zip(&r[..3]).all(|(a, b)| (a - b).abs() < 2e-5)
                        && (u - r[3]).abs() < 2e-5
                        && (1. - v - r[4]).abs() < 2e-5),
                "{file} texture corner misassociated: {p:?} {u} {v}"
            );
        }
        draft.bind().unwrap();
        let full = draft.export_full_skin().unwrap();
        let s = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
        assert_eq!(s.scene().primitives.len(), 2);
    }
}

#[test]
fn actual_static_fbx_corner_colors_survive_native_bind_and_glb_export() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("static-colors-three-r187.json")).unwrap(),
    )
    .unwrap();
    let expected = oracle["meshes"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| std::array::from_fn::<_, 4, _>(|i| r[i + 3].as_f64().unwrap() as f32))
        .collect::<Vec<_>>();
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let model = ImportedModel::open(&fixtures.join("static-colors.fbx")).unwrap();
    let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
    assert_eq!(draft.preview.indices, [0, 1, 2, 3, 4, 5]);
    assert_eq!(draft.preview.material_parts[0].indices, 0..3);
    assert_eq!(draft.preview.material_parts[1].indices, 3..6);
    assert_eq!(
        draft
            .preview
            .vertices
            .iter()
            .map(|v| v.color)
            .collect::<Vec<_>>(),
        expected
    );
    draft.bind().unwrap();
    let full = draft.export_full_skin().unwrap();
    let decoded = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
    for (i, p) in decoded.scene().primitives.iter().enumerate() {
        assert_eq!(p.color_sets.len(), 1);
        assert_eq!(p.color_sets[0].color_space, m2m_scene::ColorSpace::Linear);
        assert_eq!(
            p.color_sets[0].corners,
            expected[i * 3..i * 3 + 3]
                .iter()
                .map(|r| r.map(f64::from))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            decoded.scene().materials[p.material.unwrap().index()].name,
            oracle["meshes"][0]["materials"][i]["name"]
                .as_str()
                .unwrap()
        );
    }
}

#[test]
fn actual_opaque_skinned_fbx_color_source_and_glb_to_fbx_normal_export() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let path = fixtures.join("generic-skin-colored.fbx");
    let bytes = std::fs::read(&path).unwrap();
    let (dto, source) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&bytes).unwrap();
    let expected = dto.geometry.meshes[0]
        .primitives
        .iter()
        .map(|p| p.colors.as_ref().unwrap().clone())
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 2);
    assert_ne!(expected[0][0], expected[1][0]);
    let raw = |s: &m2m_scene::ValidatedScene| -> Vec<_> {
        s.scene()
            .primitives
            .iter()
            .map(|p| {
                let c = &p.color_sets[0];
                (
                    c.name.clone(),
                    p.triangles
                        .iter()
                        .flatten()
                        .map(|&i| c.corners[i as usize])
                        .collect::<Vec<_>>(),
                )
            })
            .collect()
    };
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    assert!(native.model.requires_source_fbx());
    assert!(native.model.can_convert_direct_material_to_glb());
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let output = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&output, 1).unwrap(),
        1
    );
    let (_, observed) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&output).unwrap();
    assert_eq!(raw(&source), raw(&observed));
    let glb = native.export_full(&bake).unwrap();
    let decoded = m2m_glb_scene::decode(&glb, &Default::default()).unwrap();
    let source_node = source
        .scene()
        .nodes
        .iter()
        .position(|n| n.instance.is_some())
        .unwrap();
    let glb_node = decoded
        .scene()
        .nodes
        .iter()
        .position(|n| n.instance.is_some())
        .unwrap();
    let source_world = source
        .geometry_world(m2m_scene::NodeId::new(source_node as u32))
        .unwrap();
    let glb_world = decoded
        .geometry_world(m2m_scene::NodeId::new(glb_node as u32))
        .unwrap();
    assert!(
        source_world.max_abs_difference(glb_world) < 2e-6,
        "source mesh attachment world must survive the GLB skin export"
    );
    for (i, p) in decoded.scene().primitives.iter().enumerate() {
        assert_eq!(
            p.color_sets[0].corners,
            expected[i]
                .iter()
                .map(|r| r.map(|v| f64::from(v as f32)))
                .collect::<Vec<_>>()
        );
    }
    let fbx = m2m_ui_gtk4::fbx_export::encode(&glb, "unity").unwrap();
    let (observed, normal_scene) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&fbx).unwrap();
    let normal_node = normal_scene
        .scene()
        .nodes
        .iter()
        .position(|n| n.instance.is_some())
        .unwrap();
    let normal_world = normal_scene
        .geometry_world(m2m_scene::NodeId::new(normal_node as u32))
        .unwrap();
    assert!(
        source_world.max_abs_difference(normal_world) < 2e-6,
        "normal FBX bind attachment changed"
    );
    let m2m_scene::BindEvidence::ExplicitWorld {
        joints: src_joints, ..
    } = &source.scene().bindings[0].evidence
    else {
        panic!("Source bind")
    };
    let m2m_scene::BindEvidence::ExplicitWorld {
        joints: dst_joints, ..
    } = &normal_scene.scene().bindings[0].evidence
    else {
        panic!("Normal bind")
    };
    for (a, b) in src_joints.iter().zip(dst_joints) {
        assert!(
            a.bone_bind_world.max_abs_difference(b.bone_bind_world) < 2e-6,
            "normal FBX bone bind changed"
        );
    }
    for (a, b) in expected.iter().zip(&observed.geometry.meshes[0].primitives) {
        for (x, y) in a
            .iter()
            .flatten()
            .zip(b.colors.as_ref().unwrap().iter().flatten())
        {
            assert!((x - y).abs() < 2e-7, "linear roundtrip {x} {y}");
        }
    }
    if let Some(dir) = std::env::var_os("M2M_QA_COLORED_EXPORT_DIR") {
        std::fs::write(Path::new(&dir).join("source-colored.fbx"), output).unwrap();
        std::fs::write(Path::new(&dir).join("source-colored.glb"), glb).unwrap();
        std::fs::write(Path::new(&dir).join("normal-colored.fbx"), fbx).unwrap();
    }
    let alpha = std::fs::read(fixtures.join("generic-skin-colored-alpha.fbx")).unwrap();
    assert!(m2m_fbx_transfer::editor_route::editor_error(
        &m2m_fbx_transfer::editor_route::decode_editor_fbx(&alpha).unwrap_err()
    )
    .contains("opaque RGBA"));
}

#[test]
fn actual_static_fbx_tangent_frame_matches_independent_blender_axes_and_glb_export() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("static-tangent-oracle.json")).unwrap(),
    )
    .unwrap();
    let rows = |name: &str| {
        oracle[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let source = std::fs::read(fixtures.join("static-tangent.fbx")).unwrap();
    let m2m_fbx_transfer::editor_route::EditorFbxScene::GenericStatic(dto) =
        m2m_fbx_transfer::editor_route::decode_editor_fbx(&source).unwrap()
    else {
        panic!("ordinary static")
    };
    let mut expected = rows("local_rows");
    for p in &dto.geometry.meshes[0].primitives {
        for (pos, t) in p.positions.iter().zip(p.tangents.as_ref().unwrap()) {
            let (i, error) = expected
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    (
                        i,
                        pos.iter()
                            .chain(t)
                            .zip(r)
                            .map(|(a, b)| (a - b).abs())
                            .fold(0., f64::max),
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(
                error < 2e-5,
                "tangent local {pos:?} {t:?}, expected {expected:?}"
            );
            expected.remove(i);
        }
    }
    assert!(expected.is_empty());
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let model = ImportedModel::open(&fixtures.join("static-tangent.fbx")).unwrap();
    let geometry = model.geometry_preview().unwrap();
    let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
    let mut expected = rows("world_rows");
    for (pos, v) in geometry.positions.iter().zip(&draft.preview.vertices) {
        let (i, error) = expected
            .iter()
            .enumerate()
            .map(|(i, r)| {
                (
                    i,
                    pos.iter()
                        .copied()
                        .chain(v.tangent.map(f64::from))
                        .zip(r)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0., f64::max),
                )
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(
            error < 2e-5,
            "tangent world {pos:?} {:?}, expected {expected:?}",
            v.tangent
        );
        expected.remove(i);
    }
    assert!(expected.is_empty());
    let tangent = draft
        .preview
        .vertices
        .iter()
        .map(|v| v.tangent.map(f64::from))
        .collect::<Vec<_>>();
    draft.bind().unwrap();
    let full = draft.export_full_skin().unwrap();
    let decoded = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
    let observed = decoded
        .scene()
        .primitives
        .iter()
        .flat_map(|p| p.corner_tangents.as_ref().unwrap().iter().copied())
        .collect::<Vec<_>>();
    assert_eq!(observed, tangent);
    let bad = std::fs::read(fixtures.join("static-tangent-missing-binormal.fbx")).unwrap();
    let err = m2m_fbx_transfer::editor_route::editor_error(
        &m2m_fbx_transfer::editor_route::decode_editor_fbx(&bad).unwrap_err(),
    );
    assert!(
        err.contains("IncompleteTangentFrame") || err.contains("UnlinkedTangentFrame"),
        "{err}"
    );
}

#[test]
fn actual_ordinary_skinned_fbx_tangent_source_glb_and_normal_fbx_roundtrip() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let path = fixtures.join("generic-skin-tangent.fbx");
    let bytes = std::fs::read(&path).unwrap();
    let (dto, source) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&bytes).unwrap();
    let expected = dto.geometry.meshes[0]
        .primitives
        .iter()
        .map(|p| p.tangents.as_ref().unwrap().clone())
        .collect::<Vec<_>>();
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("generic-skin-tangent-oracle.json")).unwrap(),
    )
    .unwrap();
    let mut oracle = oracle["local_rows"].as_array().unwrap().clone();
    for p in &dto.geometry.meshes[0].primitives {
        for (pos, t) in p.positions.iter().zip(p.tangents.as_ref().unwrap()) {
            let (i, e) = oracle
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    (
                        i,
                        pos.iter()
                            .chain(t)
                            .zip(r.as_array().unwrap())
                            .map(|(a, b)| (a - b.as_f64().unwrap()).abs())
                            .fold(0., f64::max),
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(e < 2e-5, "tangent source local");
            oracle.remove(i);
        }
    }
    assert!(oracle.is_empty());
    assert_eq!(expected.len(), 2);
    assert_eq!([expected[0][0][3], expected[1][0][3]], [1., -1.]);
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    assert!(native.model.requires_source_fbx());
    assert!(native.model.can_convert_direct_material_to_glb());
    assert_eq!(
        native
            .target
            .vertices
            .iter()
            .map(|v| v.tangent)
            .collect::<Vec<_>>(),
        expected
            .iter()
            .flatten()
            .map(|t| t.map(|v| v as f32))
            .collect::<Vec<_>>()
    );
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let output = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&output, 1).unwrap(),
        1
    );
    let glb = native.export_full(&bake).unwrap();
    let decoded = m2m_glb_scene::decode(&glb, &Default::default()).unwrap();
    for (i, p) in decoded.scene().primitives.iter().enumerate() {
        assert_eq!(
            p.corner_tangents.as_ref().unwrap(),
            &expected[i]
                .iter()
                .map(|t| t.map(|x| f64::from(x as f32)))
                .collect::<Vec<_>>()
        );
    }
    let fbx = m2m_ui_gtk4::fbx_export::encode(&glb, "unity").unwrap();
    for export in [&output, &fbx] {
        let (dto, decoded) =
            m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(export).unwrap();
        for (a, p) in expected.iter().zip(&dto.geometry.meshes[0].primitives) {
            for (x, y) in a
                .iter()
                .flatten()
                .zip(p.tangents.as_ref().unwrap().iter().flatten())
            {
                assert!((x - y).abs() < 2e-6, "tangent normal roundtrip {x} {y}");
            }
        }
        let world = |s: &m2m_scene::ValidatedScene| {
            s.geometry_world(m2m_scene::NodeId::new(
                s.scene()
                    .nodes
                    .iter()
                    .position(|n| n.instance.is_some())
                    .unwrap() as u32,
            ))
            .unwrap()
        };
        assert!(world(&source).max_abs_difference(world(&decoded)) < 2e-6);
    }
    if let Some(dir) = std::env::var_os("M2M_QA_TANGENT_EXPORT_DIR") {
        std::fs::write(Path::new(&dir).join("source-tangent.fbx"), output).unwrap();
        std::fs::write(Path::new(&dir).join("normal-tangent.fbx"), fbx).unwrap();
        std::fs::write(Path::new(&dir).join("source-tangent.glb"), glb).unwrap();
    }
}

#[test]
#[ignore = "actual Vulkan source-authenticated mirrored tangent frames with embedded normal map"]
fn authored_fbx_normal_map_frame_matches_blender_axes_and_analytic_pixels_for_both_uv_handedness() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let mut rig = NativeRetarget::open(
        &assets,
        &fixtures.join("generic-skin-tangent-normal.fbx"),
        &clip,
    )
    .unwrap()
    .target;
    assert_eq!(rig.material_parts.len(), 2);
    assert_eq!(rig.vertices.len(), 6);
    assert_eq!(
        [rig.vertices[0].tangent[3], rig.vertices[3].tangent[3]],
        [1., -1.]
    );
    for p in &mut rig.material_parts {
        let t = p.material.pbr_maps[1]
            .as_ref()
            .expect("actual embedded normal map");
        assert_eq!([t.width, t.height], [2, 2]);
        assert!(
            t.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [166, 191, 230, 255]),
            "{:?}",
            t.rgba
        );
        p.material.double_sided = true;
    }
    rig.material = rig.material_parts[0].material.clone();
    // A common rigid skin rotation exposes both faces to the opposing
    // Z components of the two actual directional lights. The authored
    // horizontal rear face otherwise receives ambient only, so no pixel
    // can witness the normal-map perturbation there.
    let rotation = Mat4::from_array([
        1., 0., 0., 0., 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1.,
    ]);
    let pose = rig
        .skin_matrices(0.)
        .into_iter()
        .map(|m| rotation.multiply(Mat4::from_array(m)).to_array())
        .collect::<Vec<_>>();
    let points = rig
        .vertices
        .iter()
        .map(|v| {
            let mut p = [0.; 3];
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w != 0. {
                    let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                    for i in 0..3 {
                        p[i] += w * q[i]
                    }
                }
            }
            p
        })
        .collect::<Vec<_>>();
    let a: [f32; 3] = std::array::from_fn(|i| points[1][i] - points[0][i]);
    let b: [f32; 3] = std::array::from_fn(|i| points[2][i] - points[0][i]);
    let normal = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = normal.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(len > 0.1);
    let normal = normal.map(|v| v / len);
    let up = if normal[1].abs() > 0.9 {
        [0., 0., 1.]
    } else {
        [0., 1., 0.]
    };
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 513,
        height: 513,
        max_frames: 1,
    })
    .unwrap();
    let oracle: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixtures.join("generic-skin-tangent-normal-oracle.json")).unwrap(),
    )
    .unwrap();
    let mut oracle = oracle["world_rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r.as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for row in &mut oracle {
        // Independent same rigid rotation applied to Blender world coordinates and tangent.
        let y = row[1];
        row[1] = -row[2];
        row[2] = y;
        let ty = row[4];
        row[4] = -row[5];
        row[5] = ty;
    }
    // The second triangle intentionally has sheared UVs. Its derivative
    // cotangent frame need not equal Blender's orthonormal authored frame.
    // Check actual pixels against the independent authored axes instead.
    let normalize = |a: [f64; 3]| {
        let norm = a.iter().map(|x| x * x).sum::<f64>().sqrt();
        a.map(|x| x / norm)
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let mat = |cols: [[f64; 3]; 3], v: [f64; 3]| {
        std::array::from_fn(|i| cols[0][i] * v[0] + cols[1][i] * v[1] + cols[2][i] * v[2])
    };
    let tone_map = |lit: [f64; 3]| {
        let input = mat(
            [
                [0.59719, 0.07600, 0.02840],
                [0.35458, 0.90834, 0.13383],
                [0.04823, 0.01566, 0.83777],
            ],
            lit.map(|v| v * 2. / 0.6),
        );
        let fit = input.map(|v| {
            (v * (v + 0.0245786) - 0.000090537) / (v * (0.983729 * v + 0.4329510) + 0.238081)
        });
        let rgb = mat(
            [
                [1.60475, -0.10208, -0.00327],
                [-0.53108, 1.10813, -0.07276],
                [-0.07367, -0.00605, 1.07602],
            ],
            fit,
        );
        rgb.map(|x| {
            let v = x.clamp(0., 1.);
            let y = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(0.41666) - 0.055
            };
            (255. * y).round() as u8
        })
    };
    let mut matched = vec![];
    for (p, vert) in points.iter().zip(&rig.vertices) {
        let match_row = oracle
            .iter()
            .find(|r| {
                p.iter()
                    .zip(&r[..3])
                    .all(|(v, r)| (f64::from(*v) - r).abs() < 2e-5)
                    && f64::from(vert.tangent[3]) == r[6]
            })
            .expect("actual world corner and authored handedness");
        matched.push(match_row);
    }
    for part in 0..2 {
        let center = std::array::from_fn(|i| {
            points[part * 3..part * 3 + 3]
                .iter()
                .map(|p| p[i])
                .sum::<f32>()
                / 3.
        });
        let row = matched[part * 3];
        let tangent: [f64; 3] = [row[3], row[4], row[5]];
        let n = normal.map(f64::from);
        let bitangent = cross(n, tangent).map(|v| v * row[6]);
        let tex = [166., 191., 230.].map(|v| v / 255. * 2. - 1.);
        let authored_normal = normalize(std::array::from_fn(|i| {
            tangent[i] * tex[0] + bitangent[i] * tex[1] + n[i] * tex[2]
        }));
        let material = &rig.material_parts[part].material;
        assert!(material.base_color_texture.is_none());
        assert!(material
            .pbr_maps
            .iter()
            .enumerate()
            .all(|(i, m)| i == 1 || m.is_none()));
        let phong = material.phong.unwrap();
        let base = material.base_color_factor.map(f64::from);
        let spec = phong.specular.map(f64::from);
        let shine = f64::from(phong.shininess);
        for sign in [1., -1.] {
            let eye = std::array::from_fn(|i| center[i] + normal[i] * 3. * sign);
            let view = Mat4::perspective(0.65, 1., 0.01, 100.)
                .unwrap()
                .multiply(Mat4::look_at(eye, center, up).unwrap())
                .to_array();
            let mut render = |r: SkinnedRig| {
                renderer.load_rig(r).unwrap();
                renderer.set_pose(pose.clone()).unwrap();
                renderer.set_view_proj(view);
                renderer.set_camera_position(eye).unwrap();
                renderer.set_shadow_strength(0.).unwrap();
                renderer
                    .set_floor_grid(FloorGridSettings {
                        visible: false,
                        ..Default::default()
                    })
                    .unwrap();
                renderer.capture_frame().unwrap().rgba
            };
            let actual = render(rig.clone());
            let n = authored_normal.map(|v| v * f64::from(sign));
            let v = normal.map(|v| f64::from(v * sign));
            let mut lit = std::array::from_fn(|i| {
                base[i] * 1.2 / std::f64::consts::PI + f64::from(phong.emissive[i])
            });
            for (light, irr) in [
                (normalize([-2., 2., 2.]), 0.184475 * 10.),
                (normalize([2., 2., -2.]), 0.184475 * 5.),
            ] {
                let h = normalize(std::array::from_fn(|i| light[i] + v[i]));
                let no_l = dot(n, light).clamp(0., 1.);
                let no_h = dot(n, h).clamp(0., 1.);
                let vo_h = dot(v, h).clamp(0., 1.);
                let f = 2f64.powf((-5.55473 * vo_h - 6.98316) * vo_h);
                let d = (shine * 0.5 + 1.) * no_h.powf(shine) / std::f64::consts::PI;
                for i in 0..3 {
                    lit[i] += no_l
                        * irr
                        * (base[i] / std::f64::consts::PI
                            + if phong.lambert {
                                0.
                            } else {
                                (spec[i] * (1. - f) + f) * 0.25 * d
                            });
                }
            }
            let expected = tone_map(lit);
            let center_index = (256 * 513 + 256) * 4;
            let actual_pixel = &actual[center_index..center_index + 4];
            assert_eq!(actual_pixel[3], 255);
            assert!(actual_pixel[..3].iter().zip(expected).all(|(&a,b)|a.abs_diff(b)<=2),"authored Blender TBN face {sign}, part {part}: actual {actual_pixel:?}, analytic {expected:?}, N {n:?}");
            let mut neutral = rig.clone();
            for p in &mut neutral.material_parts {
                p.material.pbr_maps[1] = None;
            }
            neutral.material = neutral.material_parts[0].material.clone();
            let no_map = render(neutral);
            let contribution = actual
                .as_chunks::<4>()
                .0
                .iter()
                .zip(no_map.as_chunks::<4>().0.iter())
                .filter(|(x, z)| x[3] == 255 && z[3] == 255 && x[..3] != z[..3])
                .count();
            assert!(contribution > 500);
            println!("Actual authored tangent normal map face {sign}, part {part}: pixel {actual_pixel:?}, independent analytic {expected:?}, affected {contribution}");
        }
    }
}

#[test]
fn actual_normal_map_authored_tangent_source_and_glb_routes_preserve_axes_and_image() {
    use m2m_retarget_map::{Pair, Pass};
    use m2m_scene::TextureRole;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let path = fixtures.join("generic-skin-tangent-normal.fbx");
    let raw = std::fs::read(&path).unwrap();
    let (dto, _) = m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&raw).unwrap();
    let legacy = dto.legacy_materials.as_ref().unwrap();
    assert_eq!(
        legacy
            .texture_views
            .iter()
            .filter(|v| v.slot == "normalMap")
            .count(),
        2
    );
    let image = legacy.texture_resources.as_ref().unwrap().images[0]
        .bytes
        .clone();
    let expected = dto.geometry.meshes[0]
        .primitives
        .iter()
        .flat_map(|p| {
            p.tangents
                .as_ref()
                .unwrap()
                .iter()
                .map(|t| t.map(|x| f64::from(x as f32)))
        })
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 6);
    assert_eq!([expected[0][3], expected[3][3]], [1., -1.]);
    let check_glb = |glb: &[u8]| {
        let decoded = m2m_glb_scene::decode(glb, &Default::default()).unwrap();
        let scene = decoded.scene();
        let rows = scene
            .primitives
            .iter()
            .flat_map(|p| p.corner_tangents.as_ref().unwrap().iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
        assert_eq!(
            scene
                .materials
                .iter()
                .flat_map(|m| &m.textures)
                .filter(|b| b.role == TextureRole::Normal)
                .count(),
            2
        );
        assert!(scene.images.iter().any(|i| i.encoded == image));
    };
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    assert!(native.model.requires_source_fbx());
    assert!(native.model.can_convert_direct_material_to_glb());
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let output = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(
        m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&output, 1).unwrap(),
        1
    );
    let (round, _) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&output).unwrap();
    let result = round.legacy_materials.unwrap();
    assert_eq!(result.texture_resources.unwrap().images[0].bytes, image);
    assert_eq!(
        result
            .texture_views
            .iter()
            .filter(|v| v.slot == "normalMap")
            .count(),
        2
    );
    let glb = native.export_full(&bake).unwrap();
    check_glb(&glb);
    let normal_fbx = m2m_ui_gtk4::fbx_export::encode(&glb, "unity").unwrap();
    let (observed, _) =
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(&normal_fbx).unwrap();
    let actual = observed.geometry.meshes[0]
        .primitives
        .iter()
        .flat_map(|p| p.tangents.as_ref().unwrap().iter().copied())
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    let normal_legacy = observed.legacy_materials.unwrap();
    assert_eq!(
        normal_legacy
            .texture_views
            .iter()
            .filter(|v| v.slot == "normalMap")
            .count(),
        2
    );
    assert!(normal_legacy
        .texture_resources
        .unwrap()
        .images
        .iter()
        .any(|i| i.bytes == image));

    let static_model =
        ImportedModel::open(&fixtures.join("generic-static-tangent-normal.fbx")).unwrap();
    let mut draft = RiggingDraft::prepare(&assets, static_model, SkeletonType::Human).unwrap();
    assert_eq!(
        draft
            .preview
            .material_parts
            .iter()
            .filter(|p| p.material.pbr_maps[1].is_some())
            .count(),
        2
    );
    let world = draft
        .preview
        .vertices
        .iter()
        .map(|v| v.tangent.map(f64::from))
        .collect::<Vec<_>>();
    draft.bind().unwrap();
    let static_glb = draft.export_full_skin().unwrap();
    let static_decoded = m2m_glb_scene::decode(&static_glb, &Default::default()).unwrap();
    assert_eq!(
        static_decoded
            .scene()
            .primitives
            .iter()
            .flat_map(|p| p.corner_tangents.as_ref().unwrap().iter().copied())
            .collect::<Vec<_>>(),
        world
    );
    assert!(static_decoded
        .scene()
        .images
        .iter()
        .any(|i| i.encoded == image));
    let bad = std::fs::read(fixtures.join("generic-skin-tangent-normal-transformed.fbx")).unwrap();
    let err = m2m_fbx_transfer::editor_route::decode_editor_fbx(&bad).unwrap_err();
    assert!(
        m2m_fbx_transfer::editor_route::editor_error(&err).contains("identity UV0"),
        "{err:?}"
    );
    if let Some(dir) = std::env::var_os("M2M_QA_TANGENT_NORMAL_EXPORT_DIR") {
        let d = Path::new(&dir);
        std::fs::write(d.join("source-tangent-normal.fbx"), output).unwrap();
        std::fs::write(d.join("source-tangent-normal.glb"), glb).unwrap();
        std::fs::write(d.join("normal-tangent-normal.fbx"), normal_fbx).unwrap();
        std::fs::write(d.join("static-bound-tangent-normal.glb"), static_glb).unwrap();
    }
}

#[test]
fn actual_duplicate_named_fbx_textures_preserve_distinct_sampler_and_material_links() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let path=repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-skin-tangent-normal-duplicate-label-distinct-sampler.fbx");
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let observe = |bytes: &[u8]| {
        let (dto, _) =
            m2m_fbx_transfer::generic_skin_scene::decode_generic_skin_scene(bytes).unwrap();
        let m = dto.legacy_materials.unwrap();
        let r = m.texture_resources.unwrap();
        assert_eq!(r.textures.len(), 2);
        assert_ne!(r.textures[0].source_id, r.textures[1].source_id);
        assert_eq!(r.textures[0].name, r.textures[1].name);
        let mut wraps = r.textures.iter().map(|t| t.wrap[0]).collect::<Vec<_>>();
        wraps.sort_unstable();
        assert_eq!(wraps, [0, 1]);
        assert_eq!(r.images.len(), 1);
        m.texture_views
            .iter()
            .filter(|v| v.slot == "normalMap")
            .map(|v| {
                (
                    m.materials[v.material].name.clone(),
                    r.textures[v.texture].name.clone(),
                    r.textures[v.texture].wrap,
                )
            })
            .collect::<Vec<_>>()
    };
    let src = std::fs::read(&path).unwrap();
    let expected = observe(&src);
    let mut native = NativeRetarget::open(&assets, &path, &clip).unwrap();
    native.mapping.report.pairs.clear();
    native.mapping.report.unmapped.clear();
    for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
        let t = native
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(target))
            .unwrap();
        let s = native
            .source_bones
            .iter()
            .position(|b| b.display_name.eq_ignore_ascii_case(source))
            .unwrap();
        native.mapping.report.pairs.push(Pair {
            target: t as u32,
            source: s as u32,
            pass: Pass::Existing,
        });
    }
    let bake = native.bake(&assets, &clip).unwrap();
    let output = native
        .export_native_fbx(std::slice::from_ref(&bake))
        .unwrap();
    assert_eq!(observe(&output), expected);
    if let Some(dir) = std::env::var_os("M2M_QA_TANGENT_NORMAL_EXPORT_DIR") {
        std::fs::write(
            Path::new(&dir).join("duplicate-label-distinct-sampler.fbx"),
            output,
        )
        .unwrap();
    }
}

#[test]
fn actual_static_fbx_and_glb_morph_rigging_preserves_authored_offsets() {
    use m2m_ui_gtk4::rigging::ModelTransform;
    fn near(a: [f64; 3], b: [f64; 3]) -> bool {
        a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 3e-6)
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let f = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    // Independently authored Blender basis and offsets, converted from Z-up
    // to the app's Y-up frame. Not derived from the exported candidate.
    let base = [[0., 0., 0.], [1., 0., 0.], [1., 0., -1.], [0., 0., -1.]];
    let bend = [[0.; 3], [0.; 3], [0., 0.25, 0.], [0., 0.125, 0.]];
    let widen = [[0.; 3], [0.125, 0., 0.], [0.125, 0., 0.], [0.; 3]];
    for filename in [
        "static-morph-zero.fbx",
        "static-morph-zero.glb",
        "static-morph-nonzero.fbx",
        "static-morph-nonzero.glb",
    ] {
        let weights = if filename.contains("nonzero") {
            [0.25, 0.75]
        } else {
            [0., 0.]
        };
        let effective: [[f64; 3]; 4] = std::array::from_fn(|i| {
            std::array::from_fn(|c| base[i][c] + weights[0] * bend[i][c] + weights[1] * widen[i][c])
        });
        for rotate in [false, true] {
            let model = ImportedModel::open(&f.join(filename))
                .unwrap_or_else(|e| panic!("{filename}: {e}"));
            for c in 0..3 {
                let lo = effective.iter().map(|p| p[c]).fold(f64::INFINITY, f64::min);
                let hi = effective
                    .iter()
                    .map(|p| p[c])
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(
                    (model.stats.bounds[0][c] - lo).abs() < 3e-6
                        && (model.stats.bounds[1][c] - hi).abs() < 3e-6
                );
            }
            let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
            let tr = |p: [f64; 3]| if rotate { [p[0], -p[2], p[1]] } else { p };
            if rotate {
                draft.transform_model(ModelTransform::RotateX).unwrap();
            }
            for v in &draft.preview.vertices {
                assert!(effective
                    .iter()
                    .any(|&p| near(v.position.map(f64::from), tr(p))));
            }
            draft.bind().unwrap();
            let bytes = draft.export_full_skin().unwrap();
            let decoded = m2m_glb_scene::decode(&bytes, &Default::default()).unwrap();
            let s = decoded.scene();
            assert_eq!(s.skins.len(), 1);
            let m = &s.meshes[0];
            assert_eq!(m.default_morph_weights.as_deref(), Some(weights.as_slice()));
            assert_eq!(m.morph_slots.len(), 2);
            let mut count = 0;
            let node = m2m_scene::NodeId::new(
                s.nodes.iter().position(|n| n.instance.is_some()).unwrap() as u32,
            );
            for (p_index, prim) in s.primitives.iter().enumerate() {
                assert_eq!(prim.morph_targets.len(), 2);
                for (j, p) in prim.positions.iter().enumerate() {
                    let cp = base
                        .iter()
                        .position(|&b| near(*p, tr(b)))
                        .expect("original corner");
                    let actual = decoded
                        .morph_point(node, m2m_scene::PrimitiveId::new(p_index as u32), j)
                        .unwrap();
                    assert!(
                        near(actual, tr(effective[cp])),
                        "{filename} {rotate} {cp} evaluated default {actual:?}"
                    );
                    for (slot, target) in m.morph_slots.iter().zip(&prim.morph_targets) {
                        let expected = match slot.name.as_deref() {
                            Some("BendCorner") => bend[cp],
                            Some("WidenEdge") => widen[cp],
                            v => panic!("unexpected shape {v:?}"),
                        };
                        assert!(
                            near(target.position_deltas.as_ref().unwrap()[j], tr(expected)),
                            "{filename} {rotate} {cp} {slot:?}"
                        );
                        assert!(target.corner_normal_deltas.is_some());
                    }
                    count += 1;
                }
            }
            assert_eq!(count, 6);
            if !rotate {
                if let Ok(dir) = std::env::var("M2M_STATIC_MORPH_EXPORT_DIR") {
                    std::fs::write(
                        Path::new(&dir).join(format!("{filename}.rigged.glb")),
                        &bytes,
                    )
                    .unwrap();
                }
            }
        }
    }
    let raw = std::fs::read(f.join("static-morph-zero.fbx")).unwrap();
    assert!(m2m_fbx_transfer::editor_route::decode_editor_request(&raw).is_err());
    let raw = std::fs::read(f.join("static-morph-nonzero.fbx")).unwrap();
    assert!(m2m_fbx_transfer::editor_route::decode_editor_request(&raw).is_err());
}
#[test]
fn actual_static_and_rigged_glb_morphs_emit_native_fbx_both_presets() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let fixture = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    for input in ["static-morph-zero.glb", "static-morph-nonzero.glb"] {
        let raw = std::fs::read(fixture.join(input)).unwrap();
        let model = ImportedModel::open(&fixture.join(input)).unwrap();
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        draft.bind().unwrap();
        let skin = draft.export_full_skin().unwrap();
        for (kind, source) in [("static", raw), ("skinned", skin)] {
            for preset in ["unity", "unreal"] {
                let output = m2m_ui_gtk4::fbx_export::encode(&source, preset)
                    .unwrap_or_else(|e| panic!("{input} {kind} {preset}: {e}"));
                assert!(output.starts_with(b"Kaydara FBX Binary  \0\x1a\0"));
                if kind == "static" {
                    let native =
                        m2m_fbx_transfer::editor_route::decode_native_static_editor_request(
                            &output,
                        )
                        .unwrap();
                    let m = &native.geometry().meshes[0];
                    assert_eq!(m.morph_slots.len(), 2);
                    let expected = if input.contains("nonzero") {
                        [0.25, 0.75]
                    } else {
                        [0., 0.]
                    };
                    assert_eq!(
                        m.default_morph_weights.as_deref(),
                        Some(expected.as_slice())
                    );
                }
                if let Ok(dir) = std::env::var("M2M_QA_MORPH_FBX_EXPORT_DIR") {
                    std::fs::write(
                        Path::new(&dir).join(format!("{input}-{kind}-{preset}.fbx")),
                        output,
                    )
                    .unwrap();
                }
            }
        }
    }
}
#[test]
fn actual_ordinary_skinned_fbx_and_glb_constant_morphs_preview_before_skin_and_export_basis() {
    use m2m_retarget_map::{Pair, Pass};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let f = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Rest Pose")
        .unwrap();
    let near = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 4e-6);
    let basis = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
    for input in ["skinned-morph-zero.fbx", "skinned-morph-nonzero.fbx"] {
        let raw = std::fs::read(f.join(input)).unwrap();
        assert!(m2m_fbx_transfer::editor_route::decode_editor_request(&raw).is_err());
        let mut native = NativeRetarget::open(&assets, &f.join(input), &clip)
            .unwrap_or_else(|e| panic!("{input}: {e}"));
        let SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(source)) =
            &native.model.source
        else {
            panic!("wrong source")
        };
        let original = &source.geometry.meshes[0];
        let weights = original.default_morph_weights.as_deref().unwrap();
        let expected = if input.contains("nonzero") {
            [0.25, 0.75]
        } else {
            [0., 0.]
        };
        assert_eq!(weights, expected);
        let mut row = 0;
        for p in &original.primitives {
            for &base in &p.positions {
                // Blender source fixture's raw local basis and deltas, independently authored.
                let cp = basis
                    .iter()
                    .position(|&b| near(base, b))
                    .expect("original FBX local position");
                let bend = match cp {
                    2 => 0.25,
                    3 => 0.125,
                    _ => 0.,
                };
                let widen = if cp == 1 || cp == 2 { 0.125 } else { 0. };
                let want = [
                    base[0] + expected[1] * widen,
                    base[1],
                    base[2] + expected[0] * bend,
                ];
                assert!(
                    near(native.target.vertices[row].position.map(f64::from), want),
                    "{input} {row} {want:?}"
                );
                row += 1;
            }
        }
        assert_eq!(row, 6);
        native.mapping.report.pairs.clear();
        native.mapping.report.unmapped.clear();
        for (target, source) in [("Root", "root"), ("Child", "pelvis")] {
            let t = native
                .trusted
                .bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(target))
                .unwrap();
            let s = native
                .source_bones
                .iter()
                .position(|b| b.display_name.eq_ignore_ascii_case(source))
                .unwrap();
            native.mapping.report.pairs.push(Pair {
                target: t as u32,
                source: s as u32,
                pass: Pass::Existing,
            });
        }
        let bake = native.bake(&assets, &clip).unwrap();
        let full = native.export_full(&bake).unwrap();
        let fbx = m2m_ui_gtk4::fbx_export::encode(&full, "unity").unwrap();
        assert_eq!(
            m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&fbx, 1).unwrap(),
            1
        );
        if let Ok(dir) = std::env::var("M2M_QA_SKIN_MORPH_EXPORT_DIR") {
            std::fs::write(Path::new(&dir).join(format!("{input}.retargeted.fbx")), fbx).unwrap();
        }

        let valid = m2m_glb_scene::decode(&full, &Default::default()).unwrap();
        let scene = valid.scene();
        assert_eq!(
            scene.meshes[0].default_morph_weights.as_deref(),
            Some(expected.as_slice())
        );
        assert_eq!(scene.meshes[0].morph_slots.len(), 2);
        for p in &scene.primitives {
            for &base in &p.positions {
                assert!(
                    basis.iter().any(|&b| near(base, b)),
                    "FBX exported basis was already morphed {base:?}"
                );
            }
        }
        // GLB renderer now evaluates the same default shape on load. The
        // immutable rigged source bytes remain unchanged for full retarget export.
        let glb = SkinnedRig::load_bytes(&full, None).unwrap();
        assert_eq!(glb.vertices.len(), native.target.vertices.len());
        for (a, b) in glb.vertices.iter().zip(&native.target.vertices) {
            assert!(near(a.position.map(f64::from), b.position.map(f64::from)));
            assert!(near(a.normal.map(f64::from), b.normal.map(f64::from)));
        }
        let world = (0..scene.nodes.len())
            .map(|i| valid.world(m2m_scene::NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        let matrices = glb.skin_matrices(0.);
        let mut row = 0;
        for (p_index, p) in scene.primitives.iter().enumerate() {
            for i in 0..p.positions.len() {
                let expected = valid
                    .deform_point(
                        m2m_scene::BindingId::new(0),
                        m2m_scene::PrimitiveId::new(p_index as u32),
                        i,
                        &world,
                    )
                    .unwrap();
                let v = &glb.vertices[row];
                let mut actual = [0.; 3];
                for (&j, &w) in v.joints.iter().zip(&v.weights) {
                    let m = matrices[j as usize];
                    for k in 0..3 {
                        actual[k] += f64::from(w)
                            * (f64::from(m[k]) * f64::from(v.position[0])
                                + f64::from(m[4 + k]) * f64::from(v.position[1])
                                + f64::from(m[8 + k]) * f64::from(v.position[2])
                                + f64::from(m[12 + k]));
                    }
                }
                assert!(
                    near(expected, actual),
                    "native rigid attachment world morph {expected:?} {actual:?}"
                );
                row += 1;
            }
        }
        // A distinct inverse-bind palette no longer proves this rigid attachment.
        let mut invalid = full.clone();
        let json_len = u32::from_le_bytes(invalid[12..16].try_into().unwrap()) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&invalid[20..20 + json_len]).unwrap();
        let a =
            &doc["accessors"][doc["skins"][0]["inverseBindMatrices"].as_u64().unwrap() as usize];
        let view = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        let offset = 28
            + json_len
            + view["byteOffset"].as_u64().unwrap_or(0) as usize
            + a["byteOffset"].as_u64().unwrap_or(0) as usize
            + 12 * 4;
        let change = f32::from_le_bytes(invalid[offset..offset + 4].try_into().unwrap()) + 0.125;
        invalid[offset..offset + 4].copy_from_slice(&change.to_le_bytes());
        assert!(
            SkinnedRig::load_bytes(&invalid, None).is_err(),
            "unproved rigid attachment unexpectedly admitted"
        );
        if let Ok(dir) = std::env::var("M2M_QA_SKIN_MORPH_EXPORT_DIR") {
            std::fs::write(Path::new(&dir).join(format!("{input}.glb")), full).unwrap();
        }
    }
}
#[test]
fn actual_glb_native_renderer_constant_morph_defaults_match_independent_authored_positions() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let f = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let expected = [
        [0., 0., 0.],
        [1.09375, 0., 0.],
        [1.09375, 0.0625, -1.],
        [0., 0.03125, -1.],
    ];
    for input in ["static-morph-nonzero.fbx", "static-morph-nonzero.glb"] {
        let model = ImportedModel::open(&f.join(input)).unwrap();
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        draft.bind().unwrap();
        let bytes = draft.export_full_skin().unwrap();
        let renderer = SkinnedRig::load_bytes(&bytes, None).unwrap();
        assert_eq!(renderer.vertices.len(), 6);
        for (a, b) in renderer.vertices.iter().zip(&draft.preview.vertices) {
            assert!(expected.iter().any(|e| e
                .iter()
                .zip(a.position)
                .all(|(a, b)| (a - f64::from(b)).abs() < 4e-6)));
            assert!(a
                .position
                .iter()
                .zip(b.position)
                .all(|(a, b)| (a - b).abs() < 4e-6));
            assert!(a
                .normal
                .iter()
                .zip(b.normal)
                .all(|(a, b)| (a - b).abs() < 4e-6));
        }
    }
}

#[test]
fn actual_animated_glb_shape_tracks_emit_native_fbx_both_presets() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../m2m-fbx-transfer/tests/fixtures");
    for name in ["static-animated-morph", "skinned-animated-morph"] {
        let raw = std::fs::read(dir.join(format!("{name}.glb"))).unwrap();
        let source = m2m_glb_scene::decode(&raw, &Default::default()).unwrap();
        assert_eq!(source.scene().clips.len(), 1);
        let track = source.scene().clips[0]
            .channels
            .iter()
            .find(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
            .unwrap();
        let m = source.scene().nodes[track.node.index()]
            .instance
            .as_ref()
            .unwrap()
            .mesh;
        let slots = &source.scene().meshes[m.index()].morph_slots;
        let indices = ["BendCorner", "WidenEdge"].map(|n| {
            slots
                .iter()
                .position(|s| s.name.as_deref() == Some(n))
                .unwrap()
        });
        let m2m_scene::ChannelValue::MorphWeights(keys) = &track.values else {
            unreachable!()
        };
        assert_eq!(keys.keys.len(), 25);
        assert!((keys.keys[0].time - 1. / 24.).abs() < 1e-7);
        let start = source
            .sample_morph_weights(m2m_scene::ClipId::new(0), track.node, 0.)
            .unwrap();
        assert_eq!(start[indices[0]], 0.25);
        assert_eq!(start[indices[1]], 0.75);
        for (frame, key) in keys.keys.iter().enumerate() {
            let time = key.time;
            let w = source
                .sample_morph_weights(m2m_scene::ClipId::new(0), track.node, time)
                .unwrap();
            let bend = 0.25 + 0.5 * (1. - (2. * (frame as f64 / 24.) - 1.).abs());
            assert!((w[indices[0]] - bend).abs() < 1e-6);
            assert!((w[indices[1]] - (1. - bend)).abs() < 1e-6);
        }
        for preset in ["unity", "unreal"] {
            let exported = m2m_ui_gtk4::fbx_export::encode(&raw, preset)
                .unwrap_or_else(|e| panic!("{name} {preset}: {e}"));
            assert!(exported.starts_with(b"Kaydara FBX Binary  \0\x1a\0"));
            assert_eq!(
                exported,
                m2m_ui_gtk4::fbx_export::encode(&raw, preset).unwrap()
            );
            if let Ok(dir) = std::env::var("M2M_QA_ANIMATED_MORPH_EXPORT_DIR") {
                std::fs::write(
                    Path::new(&dir).join(format!("{name}-{preset}.fbx")),
                    exported,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn actual_animated_fbx_and_glb_target_ingress_retains_separate_original_take() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let source = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    for ext in ["fbx", "glb"] {
        let path = fixtures.join(format!("skinned-combined-morph.{ext}"));
        let native = NativeRetarget::open(&assets, &path, source).unwrap();
        let authored = native.source_animation.as_ref().unwrap();
        let bytes = authored.bytes();
        let scene = m2m_glb_scene::decode(bytes, &Default::default()).unwrap();
        assert_eq!(scene.scene().clips.len(), 1);
        assert!(scene.scene().clips[0]
            .channels
            .iter()
            .any(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_))));
        let rig =
            mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig::load_animated_morph_bytes(
                bytes,
            )
            .unwrap();
        let pose0 = rig.pose_at(0.).unwrap();
        let pose1 = rig.pose_at(authored.duration / 2.).unwrap();
        assert_ne!(pose0, pose1);
        if ext == "glb" {
            assert_eq!(bytes, std::fs::read(path).unwrap());
        }
        assert!(native.target.animation.is_none());
        let oracle: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../m2m-fbx-transfer/tests/fixtures/skinned-combined-morph-oracle.json"
        ))
        .unwrap();
        let [binding] = scene.scene().bindings.as_slice() else {
            panic!("one source binding")
        };
        let morph = scene.scene().clips[0]
            .channels
            .iter()
            .find(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
            .unwrap();
        let m2m_scene::ChannelValue::MorphWeights(t) = &morph.values else {
            unreachable!()
        };
        let first = t.keys[0].time;
        let mesh = &scene.scene().meshes[binding.mesh.index()];
        let order = ["BendCorner", "WidenEdge"].map(|name| {
            mesh.morph_slots
                .iter()
                .position(|v| v.name.as_deref() == Some(name))
                .unwrap()
        });
        for sample in oracle["samples"].as_array().unwrap() {
            let time = (first + sample["seconds"].as_f64().unwrap()).min(authored.duration);
            let weights = scene
                .sample_morph_weights(m2m_scene::ClipId::new(0), morph.node, time)
                .unwrap();
            assert!(order.iter().enumerate().all(|(i, &slot)| (weights[slot]
                - sample["weights"][i].as_f64().unwrap())
            .abs()
                < 2e-6));
            let pose = rig.pose_at(time).unwrap();
            let verts = &rig.rig().vertices;
            let source_primitive = mesh.primitives[0];
            let mut rows = Vec::new();
            for (i, v) in verts.iter().enumerate() {
                let p = scene
                    .morph_point_at(
                        m2m_scene::ClipId::new(0),
                        morph.node,
                        source_primitive,
                        i,
                        time,
                    )
                    .unwrap()
                    .map(|x| x as f32);
                let mut out = [0.; 3];
                for (&j, &w) in v.joints.iter().zip(&v.weights) {
                    let p = mesh2motion_rust_fork_desktop_wgpu_renderer::Mat4::from_array(
                        pose[j as usize],
                    )
                    .transform_point(p);
                    for i in 0..3 {
                        out[i] += p[i] * w;
                    }
                }
                rows.push(out);
            }
            let expected = sample["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    [
                        p[0].as_f64().unwrap(),
                        p[2].as_f64().unwrap(),
                        -p[1].as_f64().unwrap(),
                    ]
                })
                .collect::<Vec<_>>();
            let near = |p: &[f32; 3], q: &[f64; 3]| {
                p.iter()
                    .zip(q)
                    .all(|(&a, &b)| (f64::from(a) - b).abs() < 2e-5)
            };
            assert!(
                rows.iter().all(|p| expected.iter().any(|q| near(p, q))),
                "{ext} time {time}: {rows:?}, {expected:?}"
            );
            assert!(expected.iter().all(|q| rows.iter().any(|p| near(p, q))));
        }
        if let Ok(dir) = std::env::var("M2M_QA_ANIMATED_SOURCE_EXPORT_DIR") {
            std::fs::write(
                std::path::Path::new(&dir).join(format!("original-{ext}.glb")),
                bytes,
            )
            .unwrap();
            for preset in ["unity", "unreal"] {
                let b = m2m_ui_gtk4::fbx_export::encode(bytes, preset).unwrap();
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("original-{ext}-{preset}.fbx")),
                    b,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn actual_animated_static_source_new_skin_preserves_original_shape_timeline() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let f = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    let oracle: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../m2m-fbx-transfer/tests/fixtures/static-animated-morph-oracle.json"
    ))
    .unwrap();
    for ext in ["fbx", "glb"] {
        let model = ImportedModel::open(&f.join(format!("static-animated-morph.{ext}"))).unwrap();
        assert_eq!(model.stats.animations, 1);
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        draft.bind().unwrap();
        let data = draft.export_full_skin().unwrap();
        let decoded = m2m_glb_scene::decode(&data, &Default::default()).unwrap();
        assert_eq!(decoded.scene().skins[0].joints.len(), 66);
        let [clip] = decoded.scene().clips.as_slice() else {
            panic!("one original shape take")
        };
        let [ch] = clip.channels.as_slice() else {
            panic!("only original scalar shape channel")
        };
        let m2m_scene::ChannelValue::MorphWeights(track) = &ch.values else {
            panic!("morph channel")
        };
        let node = ch.node;
        let ins = decoded.scene().nodes[node.index()]
            .instance
            .as_ref()
            .unwrap();
        let mesh = &decoded.scene().meshes[ins.mesh.index()];
        let order = ["BendCorner", "WidenEdge"].map(|name| {
            mesh.morph_slots
                .iter()
                .position(|v| v.name.as_deref() == Some(name))
                .unwrap()
        });
        let worlds = (0..decoded.scene().nodes.len())
            .map(|i| decoded.world(m2m_scene::NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        let first = track.keys[0].time;
        for sample in oracle["samples"].as_array().unwrap() {
            let time = (first + sample["seconds"].as_f64().unwrap()).min(clip.duration);
            let weights = decoded
                .sample_morph_weights(m2m_scene::ClipId::new(0), node, time)
                .unwrap();
            assert!(order.iter().enumerate().all(|(i, &slot)| (weights[slot]
                - sample["weights"][i].as_f64().unwrap())
            .abs()
                < 2e-6));
            let expected = sample["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    [
                        p[0].as_f64().unwrap(),
                        p[2].as_f64().unwrap(),
                        -p[1].as_f64().unwrap(),
                    ]
                })
                .collect::<Vec<_>>();
            let mut rows = Vec::new();
            for &p in &mesh.primitives {
                for i in 0..decoded.scene().primitives[p.index()].positions.len() {
                    rows.push(
                        decoded
                            .deform_point_at(
                                m2m_scene::ClipId::new(0),
                                ins.binding.unwrap(),
                                p,
                                i,
                                time,
                                &worlds,
                            )
                            .unwrap(),
                    );
                }
            }
            let near =
                |p: &[f64; 3], q: &[f64; 3]| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-5);
            assert!(
                rows.iter().all(|p| expected.iter().any(|q| near(p, q))),
                "{ext} time {time}: {rows:?}, {expected:?}"
            );
            assert!(expected.iter().all(|p| rows.iter().any(|q| near(p, q))));
        }
        if let Ok(dir) = std::env::var("M2M_QA_ANIMATED_STATIC_EXPORT_DIR") {
            std::fs::write(Path::new(&dir).join(format!("new-skin-{ext}.glb")), &data).unwrap();
            for preset in ["unity", "unreal"] {
                let b = m2m_ui_gtk4::fbx_export::encode(&data, preset).unwrap();
                std::fs::write(
                    Path::new(&dir).join(format!("new-skin-{ext}-{preset}.fbx")),
                    b,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn actual_animated_static_source_refuses_unrelated_node_motion() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let f = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    for (ext, expected) in [
        ("fbx", "varying node transforms"),
        ("glb", "unsupported node motion"),
    ] {
        let result = ImportedModel::open(&f.join(format!("static-animated-moving-morph.{ext}")))
            .and_then(|model| RiggingDraft::prepare(&assets, model, SkeletonType::Human));
        let text = match result {
            Ok(_) => panic!("{ext}: silently accepted unrelated node motion"),
            Err(text) => text,
        };
        assert!(text.contains(expected), "{ext}: {text}");
    }
}
