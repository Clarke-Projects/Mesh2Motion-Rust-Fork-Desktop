use m2m_retarget_map::bow_contact_profiles::{self, TRACK_NAMES};
use m2m_rig_catalog::SkeletonType;
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::{load_display, DisplayAdjustment},
};
use sha2::{Digest, Sha256};
use std::path::Path;
fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[test]
fn actual_bow_profiles_attach_to_native_playback_for_every_qualified_variant() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let human = assets.rig(SkeletonType::Human);
    let source = std::fs::read(assets.path(bow_contact_profiles::SOURCE_ID).unwrap()).unwrap();
    let source_sha = sha(&source);
    assert_eq!(source_sha, bow_contact_profiles::SOURCE_SHA256);
    let mut matched = Vec::new();
    for variant in &human.model_variations {
        let mesh = std::fs::read(assets.path(&variant.model_file).unwrap()).unwrap();
        let model_sha = sha(&mesh);
        let adjustment = DisplayAdjustment {
            source_id: bow_contact_profiles::SOURCE_ID.into(),
            variant_id: Some(variant.name.clone()),
            tracking_bone: human.position_tracking_bone_name.clone(),
            arm_warp: variant.expand_arms,
            pelvis_scale: variant.pelvis_position_scale,
        };
        let rig = load_display(&mesh, &source, &adjustment).unwrap();
        let anim = rig.animation.as_ref().unwrap();
        if let Some(p) = bow_contact_profiles::profile(
            bow_contact_profiles::SOURCE_ID,
            &source_sha,
            &variant.name,
            &model_sha,
            variant.expand_arms,
            f64::from(anim.duration),
        ) {
            for (i, name) in TRACK_NAMES.iter().enumerate() {
                let name = name.strip_suffix(".quaternion").unwrap();
                let track = anim.tracks[name].rotations.as_ref().unwrap();
                assert_eq!(track.times, p.times, "{} {} times", variant.name, name);
                let actual = track
                    .values
                    .iter()
                    .flatten()
                    .map(|v| v.to_bits())
                    .collect::<Vec<_>>();
                let expected = p.tracks[i].iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                assert_eq!(actual, expected, "{} {} values", variant.name, name);
            }
            matched.push(variant.name.as_str());
        }
        let pose = rig.skin_matrices(2.6);
        assert!(
            pose.iter().flatten().all(|v| v.is_finite()),
            "{}",
            variant.name
        );
        // Canonical source remains immutable; display only contains the
        // original Rust utility's selected channels, not raw 198-channel playback.
        assert!(anim.tracks.values().all(|t| t.scales.is_none()));
    }
    assert_eq!(
        matched,
        ["mannequin-female", "zombie"],
        "exact qualified profile inventory in curated order"
    );
}

/// Actual worker and native GPU, using the same frame request/reply as GTK.
/// One geometry upload per family, not per changed animation; verify every
/// bundled animation at start/mid/end without an owner app.
#[test]
#[ignore = "requires actual Vulkan GPU; explicitly gated by Blood"]
fn actual_all_clips_render_and_keep_gpu_materials_and_camera_stable() {
    use m2m_ui_gtk4::viewport::{RenderReply, RenderRequest, ViewportWorker};
    use std::time::{Duration, Instant};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let worker = ViewportWorker::spawn();
    let mut families = 0u64;
    let mut clips = 0u64;
    let mut generation = 0u64;
    let mut frames = 0u64;
    for entry in &assets.catalog.entries {
        families += 1;
        let model = assets.path(&entry.model_file).unwrap();
        let mut target = None;
        for clip in &entry.animations {
            clips += 1;
            let file = assets.path(&clip.file).unwrap();
            let adjustment = DisplayAdjustment {
                source_id: clip.file.clone(),
                variant_id: None,
                tracking_bone: entry.position_tracking_bone_name.clone(),
                arm_warp: 0.,
                pelvis_scale: 1.,
            };
            let mut visible_frames = 0;
            for time in [0., clip.duration as f32 * 0.5, clip.duration as f32] {
                generation += 1;
                let request = RenderRequest {
                    generation,
                    model: model.clone(),
                    clip: Some(file.clone()),
                    display: Some(adjustment.clone()),
                    time,
                    dimensions: [256, 256],
                    yaw: 0.35,
                    pitch: 0.15,
                    zoom: 1.,
                    pan: [0.; 2],
                    camera_anchor: None,
                    orthographic: false,
                    grid: false,
                    floor_rgb: 0x191d29,
                    grid_rgb: 0x353c4b,
                    bones: false,
                    wire: false,
                    light: 10.,
                    bone_opacity: 0.4,
                    overrides: None,
                    prepared: None,
                    props: vec![],
                };
                let deadline = Instant::now() + Duration::from_secs(8);
                while !worker.request(request.clone()) {
                    assert!(
                        Instant::now() < deadline,
                        "request refused {} {}",
                        entry.rig_display_name,
                        clip.name
                    );
                    std::thread::sleep(Duration::from_millis(2));
                }
                loop {
                    assert!(
                        Instant::now() < deadline,
                        "render timed out {} {}",
                        entry.rig_display_name,
                        clip.name
                    );
                    match worker.latest() {
                        Some(RenderReply::Frame(g, frame, obs)) if g == generation => {
                            assert_eq!(frame.info.width, 256);
                            assert_eq!(frame.info.format, "rgba8-premultiplied");
                            assert_eq!(frame.rgba.len(), 256 * 256 * 4);
                            assert!(
                                frame
                                    .rgba
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .all(|p| p[..3].iter().all(|&c| c <= p[3].saturating_add(1))),
                                "invalid native premultiplied pixels {} {}",
                                entry.rig_display_name,
                                clip.name
                            );
                            assert!(obs.vertices > 0 && obs.triangles > 0);
                            if frame.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0) {
                                visible_frames += 1;
                            }
                            assert_eq!(
                                obs.geometry_uploads, families,
                                "unexpected GPU reupload {} {}",
                                entry.rig_display_name, clip.name
                            );
                            assert_eq!(obs.clip_loads, clips);
                            if let Some(t) = target {
                                assert_eq!(
                                    t, obs.camera_target,
                                    "camera shifted during clip change"
                                );
                            } else {
                                target = Some(obs.camera_target);
                            }
                            frames += 1;
                            break;
                        }
                        Some(RenderReply::Error(g, e)) if g == generation => {
                            panic!("{} {} {time}: {e}", entry.rig_display_name, clip.name)
                        }
                        _ => std::thread::sleep(Duration::from_millis(2)),
                    }
                }
            }
            assert!(
                visible_frames > 0,
                "No visible frame: {} {}",
                entry.rig_display_name,
                clip.name
            );
        }
        println!(
            "{} cumulative clips={clips} actual frames={frames} geometry uploads={families}",
            entry.rig_display_name
        );
    }
    assert_eq!(families, 9);
    assert_eq!(clips, 326);
    assert_eq!(frames, 978);
    worker
        .shutdown()
        .expect("native renderer must release resources without panic");
}

/// Independently captured direct GLB source RGBA8 and packed UV hashes from
/// the actual embedded PNG and raw buffer accessors, not the native decoder.
#[test]
fn actual_male_mesh_material_is_read_from_exact_source() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{SkinnedRig, TextureFilter, TextureWrap};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets/human");
    for (name, expected_uv) in [
        (
            "model.glb",
            "87ee9daa17ec13c0564a1a82462c93a93368f4d20f16e3c122809e09a004ab46",
        ),
        (
            "variations/base.glb",
            "ed1a02988bff5c4172181edd62280e07b75529ccb6b510cb9c2d325a48080506",
        ),
    ] {
        let bytes = std::fs::read(root.join(name)).unwrap();
        let rig = SkinnedRig::load_bytes(&bytes, None).unwrap();
        assert_eq!(rig.vertices.len(), 7399);
        let texture = rig.material.base_color_texture.as_ref().unwrap();
        assert_eq!([texture.width, texture.height], [499, 500]);
        assert_eq!(
            sha(&texture.rgba),
            "8f60ea7e9505f5123fb540a9c4502a109f8b2c1beef3f929f912df381d619237"
        );
        assert_eq!(texture.sampler.wrap_u, TextureWrap::Repeat);
        assert_eq!(texture.sampler.wrap_v, TextureWrap::Repeat);
        assert_eq!(texture.sampler.mag, TextureFilter::Linear);
        assert_eq!(texture.sampler.min, TextureFilter::Linear);
        assert!(texture.sampler.use_mips);
        assert_eq!(rig.material.base_color_factor, [1.; 4]);
        assert!(rig.material.double_sided);
        let pbr = rig.material.pbr.expect("read actual glTF PBR material");
        assert_eq!(pbr.metallic, 0.);
        assert_eq!(pbr.roughness, 1.);
        assert_eq!(pbr.emissive, [0.; 3]);
        assert_eq!(pbr.alpha, m2m_scene::AlphaMode::Opaque);
        assert!(!pbr.unlit);
        let packed = rig
            .vertices
            .iter()
            .flat_map(|v| v.tex_coord.into_iter().flat_map(f32::to_le_bytes))
            .collect::<Vec<_>>();
        assert_eq!(sha(&packed), expected_uv);
        let mut counts = std::collections::BTreeMap::new();
        for v in &rig.vertices {
            let x = (v.tex_coord[0].rem_euclid(1.) * texture.width as f32).floor() as usize;
            let y = (v.tex_coord[1].rem_euclid(1.) * texture.height as f32).floor() as usize;
            let at = (y * texture.width as usize + x) * 4;
            *counts
                .entry(texture.rgba[at..at + 4].to_vec())
                .or_insert(0usize) += 1;
        }
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[&vec![69, 117, 181, 255]], 4251);
        assert_eq!(counts[&vec![241, 170, 96, 255]], 3148);
    }
}

#[test]
#[ignore = "requires explicitly supplied private Sophia fixture, not distributed in public source"]
fn actual_sophia_source_pbr_images_and_strided_uvs_are_retained() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
    let bytes = std::fs::read(
        std::path::PathBuf::from(
            std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT")
                .expect("authorized private static root"),
        )
        .join("assets/human/variations/sophia.glb"),
    )
    .unwrap();
    assert_eq!(
        sha(&bytes),
        "6faaac07d4c5c22b66a233e913007271cc1f67850a7ba24e9b63a4af69c17a5b"
    );
    let rig = SkinnedRig::load_bytes(&bytes, None).unwrap();
    assert_eq!(rig.vertices.len(), 11863);
    for (slot, digest) in [
        (
            0,
            "da6ae0f6fc48e53bd5cdede964fda4fd3370a71330e9448470ee7b746e330ede",
        ),
        (
            1,
            "eb0234774c5276c3a4ba6d342c9f01d562a34aa6f47ed0c866e2e9fef24d1e21",
        ),
    ] {
        let map = rig.material.pbr_maps[slot].as_ref().unwrap();
        assert_eq!([map.width, map.height], [1024, 1024]);
        assert_eq!(sha(&map.rgba), digest);
        let packed = rig
            .vertices
            .iter()
            .flat_map(|v| v.pbr_uv[slot].into_iter().flat_map(f32::to_le_bytes))
            .collect::<Vec<_>>();
        assert_eq!(
            sha(&packed),
            "27af3f384961cb411ba2e4c620565e4b8cb7b812ede00c7fd4b54aa8c6358eb7"
        );
    }
    assert!(rig.material.pbr_maps[2].is_none());
    assert!(rig.material.pbr_maps[3].is_none());
    assert_eq!(rig.material.pbr.unwrap().normal_scale, 1.);
}

/// Private actual GPU witness for the two independent source specular roles.
/// Neutralize only one map's pixels at a time; keep sampler, dimensions, UV,
/// selected Bow pose, source colors, skin matrices and geometry unchanged.
#[test]
#[ignore = "actual Vulkan source specular map and no-map parity witness"]
fn actual_jay_specular_strength_and_color_maps_affect_selected_bow_pixels() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, Material, MaterialTexture, NativeRenderer, PbrMaterial,
        RendererConfig, SkinnedRig,
    };
    let static_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&static_root).unwrap();
    let human = assets.rig(SkeletonType::Human);
    let historical: serde_json::Value =
        serde_json::from_str(include_str!("../../m2m-rig-catalog/data/ts-oracle.json")).unwrap();
    let jay: m2m_rig_catalog::ModelVariation = serde_json::from_value(
        historical["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rig| rig["manifest_key"] == "human")
            .unwrap()["model_variations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "jay")
            .unwrap()
            .clone(),
    )
    .unwrap();
    let private = std::path::PathBuf::from(
        std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT").expect("authorized private static root"),
    );
    let model = std::fs::read(private.join(&jay.model_file)).unwrap();
    let source = std::fs::read(assets.path(bow_contact_profiles::SOURCE_ID).unwrap()).unwrap();
    assert_eq!(
        sha(&model),
        "3273da3e250a3052aa95895d8e46543104ad4e51f17c03d17d0439a754726da4"
    );
    assert_eq!(sha(&source), bow_contact_profiles::SOURCE_SHA256);
    let rig = load_display(
        &model,
        &source,
        &DisplayAdjustment {
            source_id: bow_contact_profiles::SOURCE_ID.into(),
            variant_id: Some(jay.name.clone()),
            tracking_bone: human.position_tracking_bone_name.clone(),
            arm_warp: jay.expand_arms,
            pelvis_scale: jay.pelvis_position_scale,
        },
    )
    .unwrap();
    // Independent source PNG RGBA receipts, not derived from GPU output.
    let map_hashes: Vec<_> = rig
        .material_parts
        .iter()
        .flat_map(|part| {
            part.material.pbr_maps[4..6]
                .iter()
                .flatten()
                .map(|m| sha(&m.rgba))
        })
        .collect();
    for digest in [
        "f6e26a3411be084b8a5cdda50f0392b92dcb127c130a9b601703a6c0ebd1703c",
        "2262f419cf9a62e4ac454dc38985073bbc2334a375dd4a9234ad5e412b9e6f38",
        "a052b4055767731c3748c10e4e283f0890ab44e9df19b9f23769b63c31ed5076",
    ] {
        assert!(
            map_hashes.iter().any(|h| h == digest),
            "source specular map missing {digest}"
        );
    }

    let time = 2.65_f32; // actual reported Jay Bow 79/110 (same f32 value)
    let male =
        SkinnedRig::load(&static_root.join("assets/human/variations/base.glb"), None).unwrap();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let cameras = [
        ([0.35, 1.45, 3.8], [0., 1.0, 0.], 0.65),
        ([0.20, 1.63, 2.1], [0., 1.62, 0.], 0.3),
        ([0.40, 0.28, 2.2], [0., 0.20, 0.], 0.38),
    ];
    let mut render = |rig: &SkinnedRig, time: f32, camera: ([f32; 3], [f32; 3], f32)| {
        let (eye, target, fov) = camera;
        let pose = rig.skin_matrices(time);
        let view = Mat4::perspective(fov, 1., 0.01, 100.)
            .unwrap()
            .multiply(Mat4::look_at(eye, target, [0., 1., 0.]).unwrap())
            .to_array();
        renderer.load_rig(rig.clone()).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer.set_pose(pose).unwrap();
        renderer.capture_frame().unwrap().rgba
    };
    let same_geometry = |a: &SkinnedRig, b: &SkinnedRig, time: f32| {
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.joint_names, b.joint_names);
        assert_eq!(a.skin_matrices(time), b.skin_matrices(time));
        assert_eq!(a.vertices.len(), b.vertices.len());
        assert!(a.vertices.iter().zip(&b.vertices).all(|(a, b)| {
            a.position == b.position
                && a.normal == b.normal
                && a.joints == b.joints
                && a.weights == b.weights
                && a.tex_coord == b.tex_coord
                && a.pbr_uv == b.pbr_uv
                && a.tangent == b.tangent
                && a.color == b.color
        }));
    };
    let male_before = render(&male, 0., cameras[0]);
    let authored: Vec<_> = cameras.iter().map(|&c| render(&rig, time, c)).collect();
    for slot in [4, 5] {
        let mut neutral = rig.clone();
        let mut count = 0;
        // Only source texture pixel bytes changed: neutral white is the glTF
        // identity operand, with original sampler and all UVs retained.
        let mut whiten = |mat: &mut Material| {
            if let Some(map) = &mut mat.pbr_maps[slot] {
                map.rgba.fill(255);
                count += 1;
            }
        };
        whiten(&mut neutral.material);
        for part in &mut neutral.material_parts {
            whiten(&mut part.material);
        }
        assert!(count > 0);
        same_geometry(&rig, &neutral, time);
        let mut changed = 0;
        for (c, before) in cameras.iter().zip(&authored) {
            let frame = render(&neutral, time, *c);
            assert_eq!(frame.len(), before.len());
            assert!(
                before
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(frame.as_chunks::<4>().0.iter())
                    .all(|(a, b)| a[3] == b[3]),
                "specular operand altered geometry/alpha coverage"
            );
            changed += before
                .as_chunks::<4>()
                .0
                .iter()
                .zip(frame.as_chunks::<4>().0.iter())
                .filter(|(a, b)| a[3] == 255 && a[..3] != b[..3])
                .count();
        }
        println!("Actual Jay source specular slot {slot}: {changed} differing opaque pixels");
        assert!(
            changed > 20,
            "actual source specular role {slot} was ignored"
        );
    }

    // Same no-map material with explicit neutral identities must produce
    // byte-identical actual pixels, including after the textured Jay binds.
    let mut neutral_male = male.clone();
    let bind_neutral = |mat: &mut Material| {
        let p = mat.pbr.as_mut().unwrap();
        assert_eq!(p.source_specular_maps, [false, false]);
        assert_eq!(p.dielectric_specular, [0.04, 0.04, 0.04, 1.]);
        p.source_specular_maps = [true, true];
        p.dielectric_source = PbrMaterial::dielectric_source_from_gltf(None).unwrap();
        for slot in [4, 5] {
            mat.pbr_maps[slot] = Some(MaterialTexture {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
                sampler: Default::default(),
            });
        }
    };
    bind_neutral(&mut neutral_male.material);
    for part in &mut neutral_male.material_parts {
        bind_neutral(&mut part.material);
    }
    same_geometry(&male, &neutral_male, 0.);
    assert_eq!(
        male_before,
        render(&neutral_male, 0., cameras[0]),
        "neutral mapped branch changed no-map material"
    );
    assert_eq!(
        male_before,
        render(&male, 0., cameras[0]),
        "no-map material changed after rebind"
    );
    renderer.dispose();
}

/// Actual GPU read-back: each authored Sophia map must affect material pixels,
/// and selecting another model must not contaminate the Male's material.
#[test]
#[ignore = "actual Vulkan resource and pixel test"]
fn actual_source_pbr_maps_affect_pixels_and_rebinding_restores_male() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        Mat4, NativeRenderer, RendererConfig, SkinnedRig,
    };
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets/human/variations");
    let male = SkinnedRig::load(&root.join("base.glb"), None).unwrap();
    let sophia = SkinnedRig::load(&root.join("sophia.glb"), None).unwrap();
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let eye = [0.35, 1.45, 3.8];
    let view = Mat4::perspective(0.65, 1., 0.01, 100.)
        .unwrap()
        .multiply(Mat4::look_at(eye, [0., 1.0, 0.], [0., 1., 0.]).unwrap())
        .to_array();
    let mut render = |rig: SkinnedRig| {
        let pose = rig.skin_matrices(0.);
        renderer.load_rig(rig).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer.set_pose(pose).unwrap();
        let pixels = renderer.capture_frame().unwrap().rgba;
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 0)
                .count()
                > 1000
        );
        pixels
    };
    let before = render(male.clone());
    let authored = render(sophia.clone());
    for slot in [0, 1] {
        let mut removed = sophia.clone();
        removed.material.pbr_maps[slot] = None;
        let control = render(removed);
        let changed = authored
            .as_chunks::<4>()
            .0
            .iter()
            .zip(control.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
            .count();
        println!("Actual Sophia PBR slot {slot}: {changed} differing opaque pixels");
        assert!(changed > 100, "PBR role {slot} was ignored by actual GPU");
    }
    let restored = render(male);
    assert_eq!(
        before, restored,
        "Male material changed after other texture bindings"
    );
    renderer.dispose();
}

/// Synthetic unlit color patches with mathematically known premultiplied GPU
/// output. Tests real graphics pipelines, not a software blending substitute.
#[test]
#[ignore = "actual Vulkan alpha pipeline"]
fn actual_gltf_alpha_modes_and_transparent_draw_order() {
    use m2m_scene::AlphaMode;
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        Mat4, MaterialPart, NativeRenderer, RendererConfig, SkinnedRig,
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../native-assets/assets/human/variations/base.glb");
    let mut rig = SkinnedRig::load(&root, None).unwrap();
    let mut vertex = rig.vertices[0];
    vertex.joints = [0; 4];
    vertex.weights = [1., 0., 0., 0.];
    vertex.color = [1.; 4];
    vertex.normal = [0., 0., 1.];
    vertex.tangent = [0.; 4];
    vertex.pbr_uv = [[0.; 2]; 6];
    rig.vertices.clear();
    rig.indices.clear();
    for depth in [0.2, 0.7] {
        for p in [[-0.8, -0.8, depth], [0.8, -0.8, depth], [0., 0.8, depth]] {
            vertex.position = p;
            rig.indices.push(rig.vertices.len() as u32);
            rig.vertices.push(vertex);
        }
    }
    let mut mat = rig.material.clone();
    mat.base_color_texture = None;
    mat.pbr_maps = [None, None, None, None, None, None];
    mat.double_sided = true;
    let mut pbr = mat.pbr.unwrap();
    pbr.unlit = true;
    pbr.alpha = AlphaMode::Blend;
    mat.pbr = Some(pbr);
    let mut near = mat.clone();
    near.base_color_factor = [1., 0., 0., 0.5];
    let mut far = mat.clone();
    far.base_color_factor = [0., 0., 1., 0.5];
    // Near first in source order; native must draw far first.
    rig.material = near.clone();
    rig.material_parts = vec![
        MaterialPart {
            indices: 0..3,
            material: near.clone(),
        },
        MaterialPart {
            indices: 3..6,
            material: far.clone(),
        },
    ];
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 128,
        height: 128,
        max_frames: 1,
    })
    .unwrap();
    let pose = vec![Mat4::identity().to_array(); rig.joint_count()];
    let mut render = |rig: SkinnedRig| {
        renderer.load_rig(rig).unwrap();
        renderer.set_view_proj(Mat4::identity().to_array());
        renderer.set_pose(pose.clone()).unwrap();
        renderer.set_shadow_strength(1.).unwrap(); // actual masked shadow shader is exercised below
        let frame = renderer.capture_frame_premultiplied().unwrap();
        frame.rgba[(64 * 128 + 64) * 4..(64 * 128 + 64) * 4 + 4].to_vec()
    };
    let blended = render(rig.clone());
    println!("Near red over far blue: {blended:?}");
    assert!(blended
        .iter()
        .zip([128u8, 0, 64, 191])
        .all(|(a, b)| a.abs_diff(b) <= 2));
    rig.material_parts.reverse();
    assert_eq!(render(rig.clone()), blended);
    near.pbr.as_mut().unwrap().alpha = AlphaMode::Mask { cutoff: 0.6 };
    rig.material_parts = vec![
        MaterialPart {
            indices: 0..3,
            material: near.clone(),
        },
        MaterialPart {
            indices: 3..6,
            material: far.clone(),
        },
    ];
    let masked = render(rig.clone());
    println!("Rejected alpha mask leaves far blue: {masked:?}");
    assert!(masked
        .iter()
        .zip([0u8, 0, 128, 128])
        .all(|(a, b)| a.abs_diff(b) <= 2));
    near.pbr.as_mut().unwrap().alpha = AlphaMode::Opaque;
    rig.material_parts[0].material = near;
    let opaque = render(rig);
    assert_eq!(opaque, [255, 0, 0, 255]);
    renderer.dispose();
}

/// Actual matched close-view shadow witness for the two reported assets.
/// Output pixels are written only to an explicit private QA directory.
#[test]
#[ignore = "actual Vulkan close-up shadow witness"]
fn actual_reported_close_up_mesh_shadow_witness() {
    close_up_mesh_shadow_witness(false);
}

#[test]
#[ignore = "requires explicitly supplied private Sintel fixture and actual Vulkan"]
fn actual_private_sintel_close_up_mesh_shadow_witness() {
    close_up_mesh_shadow_witness(true);
}

fn close_up_mesh_shadow_witness(private_sintel: bool) {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig, SkinnedRig,
    };
    use std::io::Write;
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets/human");
    let output = std::path::PathBuf::from(
        std::env::var_os("M2M_SHADOW_QA_OUTPUT").expect("private capture output directory"),
    );
    assert!(
        output.is_dir()
            && output
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("native-shadow-")
    );
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 1024,
        height: 768,
        max_frames: 1,
    })
    .unwrap();
    let (name, target_y, time) = if private_sintel {
        ("sintel", 1.37, 3.55)
    } else {
        ("base", 1.43, 1.43)
    };
    {
        let model_root = if private_sintel {
            std::path::PathBuf::from(
                std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT")
                    .expect("authorized private static root"),
            )
            .join("assets/human")
        } else {
            assets.clone()
        };
        if private_sintel {
            let bytes = std::fs::read(model_root.join("variations/sintel.glb")).unwrap();
            assert_eq!(
                sha(&bytes),
                "4279836f77e3018964382cb74f1b4b681c1b76fb5a54809219e32c9de99ae117"
            );
        }
        let rig = SkinnedRig::load(
            &model_root.join(format!("variations/{name}.glb")),
            Some(&assets.join("animations/bow.glb")),
        )
        .unwrap();
        let pose = rig.skin_matrices(time);
        let eye = [0.35, target_y + 0.12, 3.1];
        let vp = Mat4::perspective(15f32.to_radians(), 1024. / 768., 0.1, 10000.)
            .unwrap()
            .multiply(Mat4::look_at(eye, [0., target_y, 0.], [0., 1., 0.]).unwrap())
            .to_array();
        renderer.load_rig(rig).unwrap();
        renderer.set_pose(pose).unwrap();
        renderer.set_view_proj(vp);
        renderer.set_camera_position(eye).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        let mut images = Vec::new();
        for (label, strength) in [("shadow-on", 1.), ("shadow-off", 0.)] {
            renderer.set_shadow_strength(strength).unwrap();
            let frame = renderer.capture_frame().unwrap();
            let mut f = std::fs::File::create(output.join(format!("{name}-{label}.pam"))).unwrap();
            write!(
                f,
                "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
                frame.info.width, frame.info.height
            )
            .unwrap();
            f.write_all(&frame.rgba).unwrap();
            assert!(
                frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] == 255)
                    .count()
                    > 10000
            );
            images.push(frame.rgba);
        }
        let changed = images[0]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(images[1].as_chunks::<4>().0)
            .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
            .count();
        println!("{name}: actual opaque shadow-sensitive pixels {changed}");
        assert!(changed > 100, "real self shadows disappeared completely");
    }
    renderer.dispose();
}

#[test]
fn actual_splitface_is_a_separate_source_material_not_a_shader_override() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let human = assets.rig(SkeletonType::Human);
    let split = &human.model_variations[0];
    let historical = m2m_rig_catalog::bundled_catalog().unwrap();
    let gold = historical
        .by_skeleton_type(SkeletonType::Human)
        .unwrap()
        .model_variations
        .iter()
        .find(|v| v.name == "base")
        .unwrap();
    assert_eq!(split.name, "mannequin-split-face");
    assert_eq!(gold.name, "base");
    assert!(!human.model_variations.iter().any(|v| v.name == "base"));
    assert_eq!(split.preview_image, "variation-previews/human/base.png");
    assert!(assets
        .path("variation-previews/human/mannequin-gold.png")
        .is_ok());
    assert_eq!(split.expand_arms, gold.expand_arms);
    assert_eq!(split.pelvis_position_scale, gold.pelvis_position_scale);
    let bb = std::fs::read(assets.path(&gold.model_file).unwrap()).unwrap();
    let sb = std::fs::read(assets.path(&split.model_file).unwrap()).unwrap();
    assert_eq!(
        sha(&bb),
        "0f4d69ed8c9a8b7ff4a4567c1ef8aa192a791837d00fc2944d3b9a68d1a475a6"
    );
    assert_eq!(
        sha(&sb),
        "c111706492d5305a7582e9519b371dc6cfb25d7a82e7493ae7a015bce4885e84"
    );
    let b = SkinnedRig::load_bytes(&bb, None).unwrap();
    let a = SkinnedRig::load_bytes(&sb, None).unwrap();
    assert_eq!(a.vertices.len(), b.vertices.len());
    assert_eq!(a.indices, b.indices);
    assert_eq!(a.joint_names, b.joint_names);
    assert_eq!(a.joint_nodes, b.joint_nodes);
    assert_eq!(
        a.inverse_bind
            .iter()
            .map(|m| m.to_array())
            .collect::<Vec<_>>(),
        b.inverse_bind
            .iter()
            .map(|m| m.to_array())
            .collect::<Vec<_>>()
    );
    let texture = a.material.base_color_texture.as_ref().unwrap();
    let original = b.material.base_color_texture.as_ref().unwrap();
    let mut changed = 0;
    let mut left = 0;
    let mut right = 0;
    let texel =
        |uv: [f32; 2], image: &mesh2motion_rust_fork_desktop_wgpu_renderer::MaterialTexture| {
            let x = (uv[0].rem_euclid(1.) * image.width as f32).floor() as usize;
            let y = (uv[1].rem_euclid(1.) * image.height as f32).floor() as usize;
            let offset = (y * image.width as usize + x) * 4;
            <[u8; 4]>::try_from(&image.rgba[offset..offset + 4]).unwrap()
        };
    for (x, y) in a.vertices.iter().zip(&b.vertices) {
        assert_eq!(x.position, y.position);
        assert_eq!(x.normal, y.normal);
        assert_eq!(x.joints, y.joints);
        assert_eq!(x.weights, y.weights);
        assert_eq!(x.tex_coord[1], y.tex_coord[1]);
        let old = texel(y.tex_coord, original);
        let new = texel(x.tex_coord, texture);
        if old == [69, 117, 181, 255] {
            assert_eq!(new, old);
            assert_eq!(x.tex_coord, y.tex_coord);
        } else {
            assert_eq!(old, [241, 170, 96, 255]);
            if x.tex_coord != y.tex_coord {
                changed += 1;
            }
            if x.position[0] < -1e-6 {
                assert_eq!(new, [69, 117, 181, 255]);
                left += 1;
            }
            if x.position[0] > 1e-6 {
                assert_eq!(new, [241, 170, 96, 255]);
                right += 1;
            }
        }
    }
    assert_eq!(changed, 3148);
    assert!(left > 1000 && right > 1000);
}

#[test]
#[ignore = "actual Vulkan split-face material witness"]
fn actual_splitface_material_renders_both_colors() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        FloorGridSettings, Mat4, NativeRenderer, RendererConfig, SkinnedRig,
    };
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets/human/variations");
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let rig = SkinnedRig::load(&root.join("mannequin-split-face.glb"), None).unwrap();
    let top = rig
        .vertices
        .iter()
        .map(|v| v.position[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let y = top - 0.14;
    let eye = [0., y, 3.];
    let vp = Mat4::perspective(10f32.to_radians(), 1., 0.1, 10000.)
        .unwrap()
        .multiply(Mat4::look_at(eye, [0., y, 0.], [0., 1., 0.]).unwrap())
        .to_array();
    let pose = rig.skin_matrices(0.);
    renderer.load_rig(rig).unwrap();
    renderer.set_pose(pose).unwrap();
    renderer.set_view_proj(vp);
    renderer.set_camera_position(eye).unwrap();
    renderer
        .set_floor_grid(FloorGridSettings {
            visible: false,
            ..Default::default()
        })
        .unwrap();
    let frame = renderer.capture_frame().unwrap();
    let mut blue_left = 0;
    let mut orange_right = 0;
    for (i, p) in frame.rgba.as_chunks::<4>().0.iter().enumerate() {
        if p[3] != 255 || !(80..350).contains(&(i / 512)) {
            continue;
        }
        if i % 512 < 256 && i16::from(p[2]) - i16::from(p[0]) > 15 {
            blue_left += 1;
        }
        if i % 512 > 256 && i16::from(p[0]) - i16::from(p[2]) > 30 {
            orange_right += 1;
        }
    }
    println!(
        "Actual split-face render: {blue_left} blue left, {orange_right} orange right head pixels"
    );
    assert!(blue_left > 1000 && orange_right > 1000);
    if let Some(output) = std::env::var_os("M2M_SPLITFACE_QA_OUTPUT") {
        std::fs::write(output, frame.rgba).unwrap();
    }
    renderer.dispose();
}
