//! Guarded real native sparse plus meshopt equivalence across five legal view
//! combinations, with separately tested invalid decoded content.
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::sha,
    full_glb_export::write_selected,
    import_scene::{ImportedModel, SourceScene},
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
const MANIFEST: &str = "91f7ef611a345f100ddb1637b2005391e1d8475997b06c28de7acd2a848c04d0";
const ENCODER: &str = "1838ec71953c9008ad2eb06bb2ab34c588e3403ed7db2206420b72dcdef208cd";
const DECODER: &str = "d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19";
fn fixture() -> (PathBuf, Value) {
    let root = PathBuf::from(
        std::env::var_os("M2M_COMBINED_SPARSE_FIXTURE_DIR")
            .expect("M2M_COMBINED_SPARSE_FIXTURE_DIR"),
    );
    let bytes = std::fs::read(root.join("manifest.json")).unwrap();
    assert_eq!(sha(&bytes), MANIFEST);
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(manifest["encoderSha256"], ENCODER);
    assert_eq!(manifest["decoderSha256"], DECODER);
    assert_eq!(manifest["cases"].as_array().unwrap().len(), 8);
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

fn verify_effective(bytes: &[u8], case: &Value) {
    let decoded = m2m_glb::parse_glb_strict(bytes, &Default::default()).unwrap();
    let index = case["accessor"].as_u64().unwrap() as usize;
    let metadata = &decoded.json()["accessors"][index];
    assert_eq!(metadata["componentType"], case["componentType"]);
    assert_eq!(
        metadata
            .get("normalized")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        case["normalized"].as_bool().unwrap()
    );
    assert_eq!(
        metadata.get("bufferView").is_some(),
        case["hasBase"].as_bool().unwrap()
    );
    assert_eq!(
        metadata["sparse"]["count"].as_u64().unwrap() as usize,
        case["sparseIndices"].as_array().unwrap().len()
    );
    assert_eq!(
        sha(&raw_rows(&decoded, index)),
        case["expectedEffectiveSha256"].as_str().unwrap()
    );
}
fn verify_receipts(bytes: &[u8], receipt: &Value) {
    let parsed = m2m_glb::parse_glb_strict(bytes, &Default::default()).unwrap();
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    let bin = &bytes[28 + len..];
    assert_eq!(
        doc["buffers"][1]["extensions"]["EXT_meshopt_compression"]["fallback"],
        true
    );
    assert_eq!(doc["buffers"][1]["byteLength"], receipt["virtualBytes"]);
    assert!(doc["buffers"][1].get("uri").is_none());
    for r in receipt["receipts"].as_array().unwrap() {
        let index = r["view"].as_u64().unwrap() as usize;
        let v = &doc["bufferViews"][index];
        let e = &v["extensions"]["EXT_meshopt_compression"];
        assert_eq!(v["buffer"], 1);
        assert_eq!(e["buffer"], 0);
        assert_eq!(e["mode"], r["mode"]);
        assert_eq!(e["byteStride"], r["stride"]);
        assert_eq!(e["count"], r["count"]);
        if r["role"] != "base" {
            assert!(v.get("byteStride").is_none());
            assert!(v.get("target").is_none());
        }
        let at = r["sourceOffset"].as_u64().unwrap() as usize;
        let n = r["physicalBytes"].as_u64().unwrap() as usize;
        assert_eq!(
            sha(&bin[at..at + n]),
            r["compressedSha256"].as_str().unwrap()
        );
        assert_eq!(
            sha(m2m_glb::read_buffer_view_bytes(&parsed, index).unwrap()),
            r["decodedSha256"].as_str().unwrap()
        );
    }
}
fn verify_geometry_material(model: &ImportedModel) {
    let SourceScene::Glb(scene) = &model.source else {
        panic!("expected actual GLB");
    };
    let s = scene.scene();
    assert_eq!(s.meshes[0].default_morph_weights, Some(vec![0.25, 0.75]));
    assert_eq!(s.meshes[0].morph_slots.len(), 2);
    assert_eq!(s.primitives[0].morph_targets.len(), 2);
    assert_eq!(
        sha(&s.images[0].encoded),
        "83af1168b9abcac6cb3d08bf1a2b3c5d96d1616dd77503185346d5bec24018d3"
    );
    assert_eq!(s.materials[0].textures[0].uv_set, 1);
}

#[test]
#[ignore = "guarded actual combined sparse meshopt native Vulkan animation and materialization"]
fn actual_combined_sparse_meshopt_native_vulkan_and_roundtrip() {
    let (root, manifest) = fixture();
    let a = assets();
    let clips = a.clips(SkeletonType::Human, PreviewTheme::Dark).unwrap();
    let clip = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    let worker = ViewportWorker::spawn();
    let mut generation = 0u64;
    let temp = Scratch::make("combined-sparse");
    let mut passed = 0;
    for case in manifest["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c.get("invalid").is_none())
    {
        let name = case["case"].as_str().unwrap();
        let files = [&case["dense"], &case["compressed"]];
        let paths = files.map(|f| root.join(f["name"].as_str().unwrap()));
        let bytes = paths.each_ref().map(|p| std::fs::read(p).unwrap());
        for (i, b) in bytes.iter().enumerate() {
            assert_eq!(sha(b), files[i]["sha256"].as_str().unwrap());
            verify_effective(b, case);
        }
        verify_receipts(&bytes[1], files[1]);
        verify_pair(&bytes[0], &bytes[1]);
        let mut source_frames = Vec::new();
        let mut default_rigs = Vec::new();
        let mut rerig_frames = Vec::new();
        let mut full = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            let model = ImportedModel::open(path).unwrap();
            verify_geometry_material(&model);
            assert_eq!(std::fs::read(model.preview_path()).unwrap(), bytes[i]);
            assert_eq!(model.stats.skins, 1);
            assert_eq!(model.stats.animations, 1);
            let owner = NativeRetarget::open(&a, path, clip).unwrap();
            assert!(owner.target.animation.is_none());
            verify_geometry_material(&owner.model);
            let authored = owner.source_animation.as_ref().unwrap();
            assert_eq!(authored.bytes(), bytes[i]);
            let source = SkinnedRig::load_animated_morph_bytes(authored.bytes()).unwrap();
            assert_ne!(
                source.pose_at(0.).unwrap(),
                source.pose_at(authored.duration / 2.).unwrap()
            );
            let mid = (authored.duration / 2.) as f32;
            let times = [0., mid, authored.duration as f32, mid];
            let frames = times
                .into_iter()
                .map(|t| {
                    render(
                        &worker,
                        owner.model.preview_path(),
                        authored.prepared.clone(),
                        t,
                        &mut generation,
                    )
                })
                .collect::<Vec<_>>();
            assert_ne!(frames[0].0.rgba, frames[1].0.rgba);
            assert_eq!(frames[1].0.rgba, frames[3].0.rgba);
            assert_eq!(frames[0].1.geometry_uploads, frames[2].1.geometry_uploads);
            source_frames.push(frames);
            default_rigs.push(owner.target.clone());
            // Direct source GLB has original physical bytes. Contained glTF is a
            // materialized single-buffer document, preserving sparse accessor metadata
            // and every effective row; run actual native Vulkan on the glTF route too.
            for suffix in ["glb", "gltf"] {
                let saved = temp.0.join(format!("{name}-source-{i}.{suffix}"));
                write_selected(&saved, authored.bytes()).unwrap();
                if suffix == "glb" {
                    assert_eq!(std::fs::read(&saved).unwrap(), bytes[i]);
                }
                let imported = ImportedModel::open(&saved).unwrap();
                verify_geometry_material(&imported);
                let contained = std::fs::read(imported.preview_path()).unwrap();
                verify_effective(&contained, case);
                verify_pair(&bytes[0], &contained);
                if suffix == "gltf" {
                    let reimport = NativeRetarget::open(&a, &saved, clip).unwrap();
                    compare_rig(&owner.target, &reimport.target);
                    let f = times[..3]
                        .iter()
                        .map(|t| {
                            render(
                                &worker,
                                reimport.model.preview_path(),
                                reimport.source_animation.as_ref().unwrap().prepared.clone(),
                                *t,
                                &mut generation,
                            )
                        })
                        .collect::<Vec<_>>();
                    compare_frames(&source_frames[i][..3], &f);
                }
            }
            let original = model.geometry_preview().unwrap();
            let geom = model.into_geometry_for_rerig().unwrap();
            assert_ne!(geom.preview_path(), path);
            assert_eq!(geom.stats.skins, 0);
            assert_eq!(geom.stats.animations, 0);
            verify_geometry_material(&geom);
            let m = geom.geometry_preview().unwrap();
            assert_eq!(original.positions, m.positions);
            assert_eq!(original.normals, m.normals);
            assert_eq!(original.triangles, m.triangles);
            let private = std::fs::read(geom.preview_path()).unwrap();
            verify_effective(&private, case);
            let d = m2m_glb::parse_glb_strict(&private, &Default::default()).unwrap();
            assert_eq!(d.json()["buffers"].as_array().unwrap().len(), 1);
            assert!(d.json()["skins"].is_null());
            assert!(d.json()["animations"].is_null());
            let before = m2m_glb::parse_glb_strict(&bytes[0], &Default::default()).unwrap();
            verify_prefix(&before, &d);
            let mut draft = RiggingDraft::prepare(&a, geom, SkeletonType::Human).unwrap();
            rerig_frames.push(vec![render(
                &worker,
                draft.model.preview_path(),
                NativeRig::new(draft.preview.clone()),
                0.,
                &mut generation,
            )]);
            draft.bind().unwrap();
            let output = draft.export_full_skin().unwrap();
            let saved = temp.0.join(format!("{name}-rerig-{i}.glb"));
            write_selected(&saved, &output).unwrap();
            let reimport = ImportedModel::open(&saved).unwrap();
            verify_geometry_material(&reimport);
            assert_eq!(reimport.stats.skins, 1);
            assert_eq!(reimport.stats.animations, 0);
            full.push(output);
            assert_eq!(std::fs::read(path).unwrap(), bytes[i]);
        }
        compare_frames(&source_frames[0], &source_frames[1]);
        compare_frames(&rerig_frames[0], &rerig_frames[1]);
        compare_rig(&default_rigs[0], &default_rigs[1]);
        verify_pair(&full[0], &full[1]);
        println!(
            "{name}: exact effective rows; Vulkan start={} mid={} end={}",
            sha(&source_frames[0][0].0.rgba),
            sha(&source_frames[0][1].0.rgba),
            sha(&source_frames[0][2].0.rgba)
        );
        passed += 1;
    }
    assert_eq!(passed, 5);
}

#[test]
#[ignore = "external pinned compressed sparse invalid decoded-content ingress witnesses"]
fn actual_combined_sparse_meshopt_precise_invalid_ingress() {
    let (root, manifest) = fixture();
    let a = assets();
    let clips = a.clips(SkeletonType::Human, PreviewTheme::Dark).unwrap();
    let clip = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    let mut passed = 0;
    for c in manifest["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c.get("invalid").is_some())
    {
        let f = &c["invalid"];
        let path = root.join(f["name"].as_str().unwrap());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), f["sha256"].as_str().unwrap());
        let detail = c["expectedRefusal"].as_str().unwrap();
        let location = if detail.contains("nonfinite") {
            "/accessors/6/sparse/values"
        } else {
            "/accessors/6/sparse/indices"
        };
        let error = m2m_glb::parse_glb_strict(&bytes, &Default::default()).unwrap_err();
        match error {
            m2m_glb::StrictGlbError::Preflight {
                kind,
                location: at,
                detail: d,
            } => {
                assert_eq!(kind, m2m_glb::StrictErrorKind::Malformed);
                assert_eq!(at, location);
                assert_eq!(d, detail);
            }
            other => panic!("wrong error type: {other}"),
        };
        assert!(m2m_glb::parse_glb(&bytes)
            .unwrap_err()
            .to_string()
            .contains(detail));
        assert!(m2m_glb::materialize_contained_glb(&bytes, 1 << 20)
            .unwrap_err()
            .to_string()
            .contains(detail));
        let err = ImportedModel::open(&path).expect_err("actual ingress admitted invalid content");
        assert!(err.contains(detail), "{err}");
        let err = NativeRetarget::open(&a, &path, clip)
            .err()
            .expect("actual retarget admitted invalid content");
        assert!(err.contains(detail), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        passed += 1;
    }
    assert_eq!(passed, 3);
}
