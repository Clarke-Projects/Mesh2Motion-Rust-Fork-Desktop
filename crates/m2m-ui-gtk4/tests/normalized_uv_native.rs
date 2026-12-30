//! Guarded real native UV gate. External synthetic fixtures are hash-pinned;
//! no user asset, fallback renderer or app/profile mutation is used.
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_scene::{ColorSpace, MagFilter, MinFilter, TextureRole, Wrap};
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::sha,
    import_scene::{ImportedModel, SourceScene},
    retarget::NativeRetarget,
    viewport::{NativeRig, RenderObservation, RenderReply, RenderRequest, ViewportWorker},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    BackendKind, Frame, SkinnedRig, TextureFilter, TextureWrap,
};
use serde_json::Value;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const MANIFEST: &str = "93e51e8fda2bdcdb69a3e6123b18d7f0d20cf957d2c31749442f2de045892888";
const TEXTURE: &str = "83af1168b9abcac6cb3d08bf1a2b3c5d96d1616dd77503185346d5bec24018d3";
const VARIANTS: [(u32, &str, &str); 3] = [
    (
        5126,
        "textured-skinned-uv-5126.glb",
        "c5ea5af29163c8453b46ac4d5da0102fb51da9ec3d3942140992fff7a79fb175",
    ),
    (
        5121,
        "textured-skinned-uv-5121.glb",
        "0e94ccd265645fa337749d7ac3a90022651a49cba7dea5793ca31c061674ebab",
    ),
    (
        5123,
        "textured-skinned-uv-5123.glb",
        "d1c41189a5fe79216d51581799f4bc8a20d72ea157512e9a432849c4f72bf5a9",
    ),
];
const UV: [[u8; 2]; 4] = [[0, 0], [255, 32], [191, 255], [64, 128]];
const RGBA: [u8; 16] = [
    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
];

fn expected_uv([u, v]: [u8; 2]) -> [f32; 2] {
    // Independent affine oracle. Source values are exactly the same f32
    // whether original storage was FLOAT, U8/255 or U16/65535.
    let x = f64::from(f32::from(u) / 255.) * 0.75;
    let y = f64::from(f32::from(v) / 255.) * 1.25;
    let (sin, cos) = 0.125_f64.sin_cos();
    [
        (0.125 + cos * x - sin * y) as f32,
        (-0.25 + sin * x + cos * y) as f32,
    ]
}

fn verify_source(model: &ImportedModel) {
    let SourceScene::Glb(scene) = &model.source else {
        panic!("expected actual GLB ingress");
    };
    let s = scene.scene();
    let p = &s.primitives[0];
    let uv = p.uv_sets.iter().find(|u| u.set == 1).unwrap();
    for (&index, actual) in p.corner_to_position.iter().zip(&uv.corners) {
        let expected = UV[index as usize].map(|v| f64::from(v) / 255.);
        assert!(actual
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 4e-8));
    }
    let material = &s.materials[p.material.unwrap().index()];
    let binding = material
        .textures
        .iter()
        .find(|b| b.role == TextureRole::BaseColor)
        .unwrap();
    assert_eq!(binding.uv_set, 1);
    assert_eq!(binding.offset, [0.125, -0.25]);
    assert_eq!(binding.scale, [0.75, 1.25]);
    assert_eq!(binding.rotation, 0.125);
    assert_eq!(binding.color_space, ColorSpace::Srgb);
    let texture = &s.textures[binding.texture.index()];
    let sampler = &s.samplers[texture.sampler.unwrap().index()];
    assert_eq!(
        (sampler.wrap_u, sampler.wrap_v),
        (Wrap::Mirror, Wrap::Clamp)
    );
    assert_eq!(
        (sampler.mag, sampler.min),
        (Some(MagFilter::Nearest), Some(MinFilter::Nearest))
    );
    assert_eq!(sha(&s.images[texture.image.index()].encoded), TEXTURE);
}

fn verify_native(rig: &SkinnedRig) {
    // Native source rig retains four position rows and original index order;
    // source TEXCOORD_1 override is tested against known coordinates, not
    // merely against the other two file encodings.
    assert_eq!(rig.vertices.len(), UV.len());
    for (v, uv) in rig.vertices.iter().zip(UV) {
        assert_eq!(v.tex_coord, expected_uv(uv));
    }
    // The real native loader stores a single-material primitive in
    // rig.material; material_parts is only populated for multi-draw.
    assert_eq!(rig.primitive_count, 1);
    assert!(rig.material_parts.is_empty());
    let image = rig.material.base_color_texture.as_ref().unwrap();
    assert_eq!([image.width, image.height], [2, 2]);
    assert_eq!(image.rgba, RGBA);
    assert_eq!(image.sampler.wrap_u, TextureWrap::Mirror);
    assert_eq!(image.sampler.wrap_v, TextureWrap::Clamp);
    assert_eq!(image.sampler.mag, TextureFilter::Nearest);
    assert_eq!(image.sampler.min, TextureFilter::Nearest);
    assert!(!image.sampler.use_mips);
}

fn render(
    worker: &ViewportWorker,
    path: &Path,
    prepared: NativeRig,
    time: f32,
    generation: &mut u64,
) -> (Frame, Box<RenderObservation>) {
    *generation += 1;
    assert!(worker.request(RenderRequest {
        generation: *generation,
        model: path.to_path_buf(),
        clip: None,
        display: None,
        time,
        dimensions: [256, 256],
        yaw: 0.35,
        pitch: 0.60,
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
        prepared: Some(prepared),
        props: vec![],
    }));
    let start = Instant::now();
    let result = loop {
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, frame, obs) => {
                    assert_eq!(g, *generation);
                    break (frame, obs);
                }
                RenderReply::Error(g, error) => panic!("native render {g}: {error}"),
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "native render timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(result.1.backend, BackendKind::Vulkan);
    assert_eq!(result.1.time, time);
    assert!(
        result
            .0
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count()
            > 100
    );
    result
}

#[test]
#[ignore = "guarded actual native Vulkan normalized UV qualification; requires synthetic fixture directory"]
fn actual_normalized_core_uv_source_and_vulkan_equivalence() {
    let fixture = std::path::PathBuf::from(
        std::env::var_os("M2M_NORMALIZED_UV_FIXTURE_DIR").expect("M2M_NORMALIZED_UV_FIXTURE_DIR"),
    );
    let manifest = std::fs::read(fixture.join("manifest.json")).unwrap();
    assert_eq!(sha(&manifest), MANIFEST);
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), VARIANTS.len());
    let assets =
        Assets::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"))
            .unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let clip = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    let worker = ViewportWorker::spawn();
    let mut generation = 0u64;
    let mut baseline: Option<Vec<(Frame, Box<RenderObservation>)>> = None;
    for (i, (component, name, source_hash)) in VARIANTS.into_iter().enumerate() {
        let path = fixture.join(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), source_hash);
        assert_eq!(manifest[i]["file"], name);
        assert_eq!(manifest[i]["sha256"], source_hash);
        assert_eq!(
            manifest[i]["byteLength"].as_u64().unwrap() as usize,
            bytes.len()
        );
        assert_eq!(manifest[i]["textureSha256"], TEXTURE);
        let glb = m2m_glb::parse_glb(&bytes).unwrap();
        let uv = glb.json()["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_1"]
            .as_u64()
            .unwrap() as usize;
        let meta = &glb.json()["accessors"][uv];
        assert_eq!(meta["componentType"], component);
        assert_eq!(meta["normalized"], component != 5126);
        let imported = ImportedModel::open(&path).unwrap();
        verify_source(&imported);
        assert_eq!(std::fs::read(imported.preview_path()).unwrap(), bytes);
        let owner = NativeRetarget::open(&assets, &path, clip).unwrap();
        verify_source(&owner.model);
        let authored = owner
            .source_animation
            .as_ref()
            .expect("actual source morph animation");
        assert_eq!(authored.bytes(), bytes);
        let actual = SkinnedRig::load_animated_morph_bytes(authored.bytes()).unwrap();
        verify_native(actual.rig());
        assert!(authored.duration > 0.);
        let midpoint = (authored.duration / 2.) as f32;
        let frames = [0., midpoint, 0.]
            .into_iter()
            .map(|time| {
                render(
                    &worker,
                    owner.model.preview_path(),
                    authored.prepared.clone(),
                    time,
                    &mut generation,
                )
            })
            .collect::<Vec<_>>();
        assert!(
            frames[0].0.rgba != frames[1].0.rgba,
            "source animation must affect actual native pixels"
        );
        assert_eq!(frames[0].0.rgba, frames[2].0.rgba, "repeat seek drift");
        assert_eq!(frames[1].1.geometry_uploads, frames[0].1.geometry_uploads);
        if let Some(reference) = &baseline {
            for ((f, o), (rf, ro)) in frames.iter().zip(reference) {
                assert_eq!(o.view_projection, ro.view_projection);
                assert_eq!(o.camera, ro.camera);
                assert_eq!(o.vertices, ro.vertices);
                assert_eq!(o.triangles, ro.triangles);
                assert_eq!(
                    f.rgba, rf.rgba,
                    "normalized {component} visible Vulkan pixel mismatch"
                );
            }
        } else {
            // Negative witness: same static rig and material, but replace
            // UVs with a constant. Prove the texture is visibly contributing.
            let correct = render(
                &worker,
                owner.model.preview_path(),
                owner.prepared.clone(),
                0.,
                &mut generation,
            );
            let mut wrong = owner.target.clone();
            for v in &mut wrong.vertices {
                v.tex_coord = [0., 0.];
            }
            let control = render(
                &worker,
                owner.model.preview_path(),
                NativeRig::new(wrong),
                0.,
                &mut generation,
            );
            let changed = correct
                .0
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(control.0.rgba.as_chunks::<4>().0)
                .filter(|(a, b)| a[3] == 255 && b[3] == 255 && a[..3] != b[..3])
                .count();
            assert!(
                changed > 100,
                "texture not visibly represented: {changed} differing pixels"
            );
            println!("constant UV control: {changed} visible Vulkan pixels changed");
        }
        println!(
            "{name} exact source={source_hash} start={} midpoint={}",
            sha(&frames[0].0.rgba),
            sha(&frames[1].0.rgba)
        );
        if baseline.is_none() {
            baseline = Some(frames);
        }
    }
}
