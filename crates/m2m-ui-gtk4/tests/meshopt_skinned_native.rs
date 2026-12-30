//! Guarded real skinned meshopt materialization witnesses: synthetic textured
//! animated morph and actual bundled Human host, both genuine virtual fallback.
use m2m_rig_catalog::{props::PropSide, PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::sha,
    full_glb_export::write_selected,
    import_scene::{ImportedModel, SourceScene},
    props::PropRequest,
    retarget::NativeRetarget,
    rigging::RiggingDraft,
    viewport::{NativeRig, RenderObservation, RenderReply, RenderRequest, ViewportWorker},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{BackendKind, Frame, SkinnedRig};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const MANIFEST: &str = "d3a68c4ad712291d45698dc8cb79ea8d6132fcae031de8dc2d89cbf6706923dc";
const ENCODER: &str = "1838ec71953c9008ad2eb06bb2ab34c588e3403ed7db2206420b72dcdef208cd";
const DECODER: &str = "d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19";
const SKIN: [(&str, &str); 2] = [
    (
        "animated-textured-morph-dense.glb",
        "c5ea5af29163c8453b46ac4d5da0102fb51da9ec3d3942140992fff7a79fb175",
    ),
    (
        "animated-textured-morph-compressed.glb",
        "f05b906a35165fab66fe1070e457365aa077357c865b4b733f32ce13a55d42e4",
    ),
];
const HUMAN: [(&str, &str); 2] = [
    (
        "human-prop-host-dense.glb",
        "bce15f56f0ca4daf4e085337b2412116ab18d3165cb51ea672d1cb9f1194b37f",
    ),
    (
        "human-prop-host-compressed.glb",
        "437d5f52e993432f421ffdeea9f0c468432ff8fc4aa65874d14a765109464da5",
    ),
];
fn fixture() -> (PathBuf, Value) {
    let root = PathBuf::from(
        std::env::var_os("M2M_MESHOPT_SKIN_FIXTURE_DIR").expect("M2M_MESHOPT_SKIN_FIXTURE_DIR"),
    );
    let bytes = std::fs::read(root.join("manifest.json")).unwrap();
    assert_eq!(sha(&bytes), MANIFEST);
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), 2);
    (root, manifest)
}
fn assets() -> Assets {
    Assets::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"))
        .unwrap()
}
struct Scratch(PathBuf);
impl Scratch {
    fn make(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "m2m-meshopt-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn raw_rows(g: &m2m_glb::Glb, i: usize) -> Vec<u8> {
    use m2m_glb::Accessor;
    match m2m_glb::read_accessor(g, i).unwrap() {
        Accessor::Float(v) => v.into_iter().flat_map(f32::to_le_bytes).collect(),
        Accessor::U8(v) => v,
        Accessor::U16(v) => v.into_iter().flat_map(u16::to_le_bytes).collect(),
        Accessor::U32(v) => v.into_iter().flat_map(u32::to_le_bytes).collect(),
    }
}
fn verify_prefix(a: &m2m_glb::Glb, b: &m2m_glb::Glb) {
    for (i, meta) in a.json()["accessors"].as_array().unwrap().iter().enumerate() {
        assert_eq!(meta, &b.json()["accessors"][i]);
        assert_eq!(raw_rows(a, i), raw_rows(b, i), "accessor {i}");
    }
    for i in 0..a.json()["bufferViews"].as_array().unwrap().len() {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(a, i).unwrap(),
            m2m_glb::read_buffer_view_bytes(b, i).unwrap(),
            "bufferView {i}"
        );
    }
}
fn verify_pair(a: &[u8], b: &[u8]) {
    let a = m2m_glb::parse_glb_strict(a, &Default::default()).unwrap();
    let b = m2m_glb::parse_glb_strict(b, &Default::default()).unwrap();
    verify_prefix(&a, &b);
    verify_prefix(&b, &a);
    for key in [
        "meshes",
        "nodes",
        "scenes",
        "scene",
        "skins",
        "animations",
        "materials",
        "textures",
        "images",
        "samplers",
    ] {
        assert_eq!(a.json()[key], b.json()[key], "source {key}");
    }
}
fn verify_virtual(bytes: &[u8], oracle: &Value) {
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    let bin = &bytes[28 + len..];
    assert_eq!(doc["buffers"].as_array().unwrap().len(), 2);
    assert!(doc["buffers"][1].get("uri").is_none());
    assert_eq!(
        doc["buffers"][1]["extensions"]["EXT_meshopt_compression"]["fallback"],
        true
    );
    assert_eq!(
        doc["buffers"][1]["byteLength"],
        oracle["virtualFallbackBytes"]
    );
    assert_eq!(
        doc["buffers"][0]["byteLength"],
        oracle["compressedPhysicalBytes"]
    );
    assert!(doc["extensionsRequired"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == "EXT_meshopt_compression"));
    let parsed = m2m_glb::parse_glb_strict(bytes, &Default::default()).unwrap();
    for receipt in oracle["receipts"].as_array().unwrap() {
        let i = receipt["view"].as_u64().unwrap() as usize;
        let view = &doc["bufferViews"][i];
        let ext = &view["extensions"]["EXT_meshopt_compression"];
        assert_eq!(view["buffer"], 1);
        assert_eq!(view["byteOffset"], receipt["virtualOffset"]);
        assert_eq!(ext["buffer"], 0);
        assert_eq!(ext["byteOffset"], receipt["sourceOffset"]);
        assert_eq!(ext["byteLength"], receipt["physicalBytes"]);
        assert_eq!(ext["mode"], "ATTRIBUTES");
        assert_eq!(ext["byteStride"], receipt["stride"]);
        assert_eq!(ext["count"], receipt["count"]);
        let at = receipt["sourceOffset"].as_u64().unwrap() as usize;
        let count = receipt["physicalBytes"].as_u64().unwrap() as usize;
        assert_eq!(
            sha(&bin[at..at + count]),
            receipt["compressedSha256"].as_str().unwrap()
        );
        assert_eq!(bin[at] as u64, receipt["header"].as_u64().unwrap());
        let source = m2m_glb::read_buffer_view_bytes(&parsed, i).unwrap();
        assert_eq!(
            source.len() as u64,
            receipt["decodedBytes"].as_u64().unwrap()
        );
        assert_eq!(sha(source), receipt["decodedSha256"].as_str().unwrap());
    }
}
fn pair(root: &Path, oracle: &Value, files: [(&str, &str); 2]) -> [Vec<u8>; 2] {
    assert_eq!(oracle["encoderSha256"], ENCODER);
    assert_eq!(oracle["decoderSha256"], DECODER);
    let bytes = files.map(|(name, hash)| {
        let data = std::fs::read(root.join(name)).unwrap();
        assert_eq!(sha(&data), hash);
        data
    });
    assert_eq!(sha(&bytes[0]), oracle["denseSha256"].as_str().unwrap());
    assert_eq!(sha(&bytes[1]), oracle["compressedSha256"].as_str().unwrap());
    verify_virtual(&bytes[1], oracle);
    verify_pair(&bytes[0], &bytes[1]);
    bytes
}
fn compare_rig(a: &SkinnedRig, b: &SkinnedRig) {
    assert_eq!(a.indices, b.indices);
    assert_eq!(a.vertices.len(), b.vertices.len());
    assert_eq!(a.joint_names, b.joint_names);
    assert_eq!(a.inverse_bind, b.inverse_bind);
    assert_eq!(a.skin_matrices(0.), b.skin_matrices(0.));
    for (a, b) in a.vertices.iter().zip(&b.vertices) {
        assert_eq!(a.position, b.position);
        assert_eq!(a.normal, b.normal);
        assert_eq!(a.tangent, b.tangent);
        assert_eq!(a.weights, b.weights);
        assert_eq!(a.joints, b.joints);
        assert_eq!(a.tex_coord, b.tex_coord);
        assert_eq!(a.pbr_uv, b.pbr_uv);
        assert_eq!(a.color, b.color);
    }
    assert_eq!(a.material_parts.len(), b.material_parts.len());
    for (a, b) in a.material_parts.iter().zip(&b.material_parts) {
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.material.base_color_factor, b.material.base_color_factor);
        if let Some(a) = &a.material.base_color_texture {
            let b = b.material.base_color_texture.as_ref().unwrap();
            assert_eq!(a.rgba, b.rgba);
            assert_eq!(a.sampler, b.sampler);
            assert_eq!([a.width, a.height], [b.width, b.height]);
        } else {
            assert!(b.material.base_color_texture.is_none());
        }
    }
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
        props: vec![]
    }));
    let start = Instant::now();
    let result = loop {
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, f, o) => {
                    assert_eq!(g, *generation);
                    break (f, o);
                }
                RenderReply::Error(g, e) => panic!("native render {g}: {e}"),
            }
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(result.1.backend, BackendKind::Vulkan);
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
fn compare_frames(a: &[(Frame, Box<RenderObservation>)], b: &[(Frame, Box<RenderObservation>)]) {
    assert_eq!(a.len(), b.len());
    for ((a, ao), (b, bo)) in a.iter().zip(b) {
        assert_eq!(ao.view_projection, bo.view_projection);
        assert_eq!(ao.camera, bo.camera);
        assert_eq!(ao.vertices, bo.vertices);
        assert_eq!(ao.triangles, bo.triangles);
        assert_eq!(a.rgba, b.rgba);
    }
}

#[test]
#[ignore = "guarded actual native skinned meshopt animation, rerig and source roundtrip"]
fn actual_meshopt_skinned_source_animation_rerig_and_roundtrip() {
    let (root, manifest) = fixture();
    let bytes = pair(&root, &manifest[0], SKIN);
    let a = assets();
    let clips = a.clips(SkeletonType::Human, PreviewTheme::Dark).unwrap();
    let clip = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    let worker = ViewportWorker::spawn();
    let mut generation = 0u64;
    let temp = Scratch::make("skin");
    let mut source_frames = Vec::new();
    let mut static_frames = Vec::new();
    let mut rerig_frames = Vec::new();
    let mut rigs = Vec::new();
    let mut full = Vec::new();
    for (i, (name, _)) in SKIN.into_iter().enumerate() {
        let path = root.join(name);
        let model = ImportedModel::open(&path).unwrap();
        assert_eq!(std::fs::read(model.preview_path()).unwrap(), bytes[i]);
        assert_eq!(model.stats.skins, 1);
        assert_eq!(model.stats.animations, 1);
        let owner = NativeRetarget::open(&a, &path, clip).unwrap();
        assert!(
            owner.target.animation.is_none(),
            "static default must not consume source timeline"
        );
        let source = owner.source_animation.as_ref().unwrap();
        assert_eq!(source.bytes(), bytes[i]);
        let animated = SkinnedRig::load_animated_morph_bytes(source.bytes()).unwrap();
        assert_ne!(
            animated.pose_at(0.).unwrap(),
            animated.pose_at(source.duration / 2.).unwrap()
        );
        let times = [0., (source.duration / 2.) as f32, 0.];
        let frames = times
            .into_iter()
            .map(|t| {
                render(
                    &worker,
                    owner.model.preview_path(),
                    source.prepared.clone(),
                    t,
                    &mut generation,
                )
            })
            .collect::<Vec<_>>();
        assert_ne!(frames[0].0.rgba, frames[1].0.rgba);
        assert_eq!(frames[0].0.rgba, frames[2].0.rgba);
        assert_eq!(frames[0].1.geometry_uploads, frames[1].1.geometry_uploads);
        source_frames.push(frames);
        static_frames.push(vec![render(
            &worker,
            owner.model.preview_path(),
            owner.prepared.clone(),
            0.,
            &mut generation,
        )]);
        rigs.push(owner.target.clone());
        for suffix in ["glb", "gltf"] {
            let saved = temp.0.join(format!("source-{i}.{suffix}"));
            write_selected(&saved, source.bytes()).unwrap();
            if suffix == "glb" {
                assert_eq!(std::fs::read(&saved).unwrap(), bytes[i]);
            }
            let imported = ImportedModel::open(&saved).unwrap();
            let contained = std::fs::read(imported.preview_path()).unwrap();
            verify_pair(&bytes[0], &contained);
            let reimport = NativeRetarget::open(&a, &saved, clip).unwrap();
            let f = times
                .into_iter()
                .map(|t| {
                    render(
                        &worker,
                        reimport.model.preview_path(),
                        reimport.source_animation.as_ref().unwrap().prepared.clone(),
                        t,
                        &mut generation,
                    )
                })
                .collect::<Vec<_>>();
            compare_frames(&source_frames[i], &f);
            compare_rig(&owner.target, &reimport.target);
        }
        let original = model.geometry_preview().unwrap();
        let geometry = model.into_geometry_for_rerig().unwrap();
        assert_ne!(geometry.preview_path(), path);
        assert_eq!(geometry.stats.skins, 0);
        assert_eq!(geometry.stats.animations, 0);
        let geom = geometry.geometry_preview().unwrap();
        assert_eq!(original.positions, geom.positions);
        assert_eq!(original.normals, geom.normals);
        assert_eq!(original.triangles, geom.triangles);
        let private = std::fs::read(geometry.preview_path()).unwrap();
        let p = m2m_glb::parse_glb_strict(&private, &Default::default()).unwrap();
        let before = m2m_glb::parse_glb_strict(&bytes[0], &Default::default()).unwrap();
        verify_prefix(&before, &p);
        assert_eq!(p.json()["buffers"].as_array().unwrap().len(), 1);
        assert!(p.json()["skins"].is_null());
        assert!(p.json()["animations"].is_null());
        for key in ["materials", "textures", "samplers", "images"] {
            assert_eq!(p.json()[key], before.json()[key]);
        }
        let SourceScene::Glb(geo_scene) = &geometry.source else {
            panic!("expected actual private GLB");
        };
        assert_eq!(
            geo_scene.scene().meshes[0].default_morph_weights,
            Some(vec![0.25, 0.75])
        );
        let mut draft = RiggingDraft::prepare(&a, geometry, SkeletonType::Human).unwrap();
        rerig_frames.push(vec![render(
            &worker,
            draft.model.preview_path(),
            NativeRig::new(draft.preview.clone()),
            0.,
            &mut generation,
        )]);
        draft.bind().unwrap();
        let output = draft.export_full_skin().unwrap();
        let saved = temp.0.join(format!("rerig-{i}.glb"));
        write_selected(&saved, &output).unwrap();
        let model = ImportedModel::open(&saved).unwrap();
        assert_eq!(model.stats.skins, 1);
        assert_eq!(model.stats.animations, 0);
        let SourceScene::Glb(s) = &model.source else {
            panic!("expected GLB");
        };
        assert_eq!(
            s.scene().meshes[0].default_morph_weights,
            Some(vec![0.25, 0.75])
        );
        assert_eq!(s.scene().meshes[0].morph_slots.len(), 2);
        assert_eq!(
            sha(&s.scene().images[0].encoded),
            "83af1168b9abcac6cb3d08bf1a2b3c5d96d1616dd77503185346d5bec24018d3"
        );
        full.push(output);
        assert_eq!(std::fs::read(&path).unwrap(), bytes[i]);
    }
    compare_frames(&source_frames[0], &source_frames[1]);
    compare_frames(&static_frames[0], &static_frames[1]);
    compare_frames(&rerig_frames[0], &rerig_frames[1]);
    compare_rig(&rigs[0], &rigs[1]);
    verify_pair(&full[0], &full[1]);
}

#[test]
#[ignore = "guarded real Human meshopt host plus full source prop and animation materialization"]
fn actual_meshopt_human_host_full_props_and_animation() {
    let (root, manifest) = fixture();
    let bytes = pair(&root, &manifest[1], HUMAN);
    let a = assets();
    let family = SkeletonType::Human;
    let clips = a.clips(family, PreviewTheme::Dark).unwrap();
    let bow = clips.iter().find(|c| c.id == "Bow").unwrap();
    let request = PropRequest::from_catalog(&a, family, PropSide::Right, "Shovel").unwrap();
    let prop_bytes = std::fs::read(&request.asset).unwrap();
    let prop = m2m_glb::parse_glb_strict(&prop_bytes, &Default::default()).unwrap();
    let temp = Scratch::make("human-props");
    let mut outputs = Vec::new();
    let mut animated_outputs = Vec::new();
    for (i, base) in bytes.iter().enumerate() {
        let before = m2m_glb::parse_glb_strict(base, &Default::default()).unwrap();
        let out =
            m2m_ui_gtk4::props::append_to_export(base, std::slice::from_ref(&request)).unwrap();
        let parsed = m2m_glb::parse_glb_strict(&out, &Default::default()).unwrap();
        verify_prefix(&before, &parsed);
        assert_eq!(before.json()["skins"], parsed.json()["skins"]);
        let vb = before.json()["bufferViews"].as_array().unwrap().len();
        let ab = before.json()["accessors"].as_array().unwrap().len();
        for j in 0..prop.json()["bufferViews"].as_array().unwrap().len() {
            assert_eq!(
                m2m_glb::read_buffer_view_bytes(&prop, j).unwrap(),
                m2m_glb::read_buffer_view_bytes(&parsed, vb + j).unwrap()
            );
        }
        for j in 0..prop.json()["accessors"].as_array().unwrap().len() {
            assert_eq!(raw_rows(&prop, j), raw_rows(&parsed, ab + j));
        }
        outputs.push(out);
        let animated = m2m_ui_gtk4::display_export::export_mixed(
            base,
            family.key(),
            &[("Bow".into(), std::fs::read(&bow.file).unwrap(), None)],
        )
        .unwrap();
        let animated_before = m2m_glb::parse_glb_strict(&animated, &Default::default()).unwrap();
        verify_prefix(&before, &animated_before);
        let output =
            m2m_ui_gtk4::props::append_to_export(&animated, std::slice::from_ref(&request))
                .unwrap();
        let actual = m2m_glb::parse_glb_strict(&output, &Default::default()).unwrap();
        verify_prefix(&animated_before, &actual);
        assert_eq!(actual.json()["skins"], animated_before.json()["skins"]);
        assert_eq!(
            actual.json()["animations"],
            animated_before.json()["animations"]
        );
        let saved = temp.0.join(format!("human-bow-prop-{i}.glb"));
        write_selected(&saved, &output).unwrap();
        let imported = ImportedModel::open(&saved).unwrap();
        assert_eq!(imported.stats.skins, 1);
        assert_eq!(imported.stats.animations, 1);
        animated_outputs.push(output);
        assert_eq!(std::fs::read(root.join(HUMAN[i].0)).unwrap(), *base);
    }
    verify_pair(&outputs[0], &outputs[1]);
    verify_pair(&animated_outputs[0], &animated_outputs[1]);
    assert_eq!(std::fs::read(&request.asset).unwrap(), prop_bytes);
}
