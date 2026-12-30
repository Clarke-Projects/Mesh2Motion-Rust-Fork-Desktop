//! Guarded real native Vulkan meshopt TRIANGLES/INDICES dense/compressed witness.
//! Every fixture and independent Three oracle is hash-pinned. No user asset.
//! U32 codec storage is exercised with compact valid mesh indices; high-value U32 deltas remain in low-level oracles.
use m2m_rig_catalog::SkeletonType;
use m2m_scene::ValidatedScene;
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::sha,
    full_glb_export::write_selected,
    import_scene::{ImportedModel, SourceScene},
    rigging::RiggingDraft,
    viewport::{NativeRig, RenderObservation, RenderReply, RenderRequest, ViewportWorker},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{BackendKind, Frame, SkinnedRig};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MANIFEST: &str = "2237abc10ff0641a0319e083fc6153eb72bf8d776712341fc8a6fa54f68e946c";
const ORACLE: &str = "d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19";
const ENCODER: &str = "1838ec71953c9008ad2eb06bb2ab34c588e3403ed7db2206420b72dcdef208cd";
const CASES: [(&str, &str, usize); 8] = [
    (
        "index-triangles-u16-dense.glb",
        "5fb10f3e005293289772ba45c098d978770e8845becb234c0866c02692b94367",
        2,
    ),
    (
        "index-triangles-u16-compressed.glb",
        "d895654915348e130d7245f64a110d8e49851475f0ab29e9952c075f5b0483a0",
        2,
    ),
    (
        "index-triangles-u32-dense.glb",
        "eecda8d6139fb8aea77c4aab043eb983b9e6b97aad6cd033311d0b0e8166581b",
        4,
    ),
    (
        "index-triangles-u32-compressed.glb",
        "6be04d597f310684a80c3a3ea2e3eb88228145ad9265a39eea4b83acc5b5f7b8",
        4,
    ),
    (
        "index-indices-u16-dense.glb",
        "f176de567d49737d7ce60a7b6f0bef1332181d4f23e49210be1afb599c9b487d",
        2,
    ),
    (
        "index-indices-u16-compressed.glb",
        "4c2e9fe7b577003e928ea6e76b305be91e48492f3c418e611fb09a52fa3b9cf4",
        2,
    ),
    (
        "index-indices-u32-dense.glb",
        "9912d5e997c8b63212bb5ddcc9745a2024981ddcce1de6f483e5a1117b06944f",
        4,
    ),
    (
        "index-indices-u32-compressed.glb",
        "4a636bd932fe81068e8dc7a43354d4d5867b774a47efdfc2ab745900ab202e33",
        4,
    ),
];
fn scene(model: &ImportedModel) -> &ValidatedScene {
    let SourceScene::Glb(scene) = &model.source else {
        panic!("expected actual GLB ingress");
    };
    scene
}
fn vec3(row: &Value) -> [f64; 3] {
    std::array::from_fn(|i| row[i].as_f64().unwrap())
}
fn verify_raw(bytes: &[u8], row: &Value, stride: usize) -> Vec<u32> {
    let glb = m2m_glb::parse_glb_strict(bytes, &m2m_glb::StrictLimits::default()).unwrap();
    let expected = row["expected_indices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap() as u32)
        .collect::<Vec<_>>();
    let raw = m2m_glb::read_buffer_view_bytes(&glb, 2).unwrap();
    assert_eq!(sha(raw), row["decoded_index_sha256"].as_str().unwrap());
    let indices = m2m_glb::read_accessor(&glb, 2).unwrap();
    assert_eq!(
        glb.json()["accessors"][2]["componentType"],
        if stride == 2 { 5123 } else { 5125 }
    );
    assert_eq!(indices.len(), 36);
    assert_eq!(
        (0..indices.len())
            .map(|i| indices.index(i).unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    let positions = m2m_glb::read_accessor(&glb, 0).unwrap();
    let normals = m2m_glb::read_accessor(&glb, 1).unwrap();
    assert_eq!(positions.len(), 72);
    assert_eq!(normals.len(), 72);
    for i in 0..24 {
        assert_eq!(
            positions.float3(i).unwrap(),
            vec3(&row["positions"][i]).map(|v| v as f32)
        );
        assert_eq!(
            normals.float3(i).unwrap(),
            vec3(&row["normals"][i]).map(|v| v as f32)
        );
    }
    let mut triangles = std::collections::BTreeSet::new();
    for tri in expected.as_chunks::<3>().0 {
        let p = tri.map(|i| positions.float3(i as usize).unwrap());
        let mut key = p.map(|v| v.map(f32::to_bits));
        key.sort();
        assert!(triangles.insert(key), "duplicate geometric triangle");
        let u = std::array::from_fn::<_, 3, _>(|i| p[1][i] - p[0][i]);
        let v = std::array::from_fn::<_, 3, _>(|i| p[2][i] - p[0][i]);
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        assert_eq!(
            cross,
            normals.float3(tri[0] as usize).unwrap(),
            "degenerate or reversed face"
        );
    }
    assert_eq!(triangles.len(), 12);
    assert_eq!(row["unique_triangles"], 12);
    assert_eq!(row["area"], 6.0);
    expected
}
fn verify_canonical(model: &ImportedModel, indices: &[u32], row: &Value) {
    let s = scene(model).scene();
    assert_eq!(s.primitives.len(), 1);
    let p = &s.primitives[0];
    assert_eq!(p.positions.len(), 24);
    assert_eq!(p.corner_to_position, indices);
    assert_eq!(p.triangles.len(), 12);
    let n = p.corner_normals.as_ref().expect("authored normals dropped");
    assert_eq!(n.len(), indices.len());
    for (i, &id) in indices.iter().enumerate() {
        assert_eq!(
            p.positions[id as usize],
            vec3(&row["positions"][id as usize])
        );
        assert_eq!(n[i], vec3(&row["normals"][id as usize]));
    }
    let material = &s.materials[p.material.unwrap().index()];
    assert!(material.double_sided);
}
fn verify_preview(rig: &SkinnedRig, indices: &[u32], row: &Value) {
    assert_eq!(rig.vertices.len(), indices.len());
    assert_eq!(rig.indices.len(), indices.len());
    assert_eq!(rig.indices, (0..indices.len() as u32).collect::<Vec<_>>());
    for (v, &id) in rig.vertices.iter().zip(indices) {
        assert_eq!(
            v.position,
            vec3(&row["positions"][id as usize]).map(|v| v as f32)
        );
        assert_eq!(
            v.normal,
            vec3(&row["normals"][id as usize]).map(|v| v as f32)
        );
    }
    assert_eq!(rig.material.base_color_factor, [0.2, 0.6, 0.9, 1.]);
    assert!(rig.material.double_sided);
}
fn verify_full(model: &ImportedModel, rig: &SkinnedRig) {
    let s = scene(model).scene();
    assert!(!s.bindings.is_empty(), "fitted skin was lost");
    let p = &s.primitives[0];
    let n = p.corner_normals.as_ref().expect("normal export dropped");
    assert_eq!(p.positions.len(), rig.vertices.len());
    assert_eq!(n.len(), rig.vertices.len());
    assert_eq!(p.triangles.len(), 12);
    for (i, &id) in p.corner_to_position.iter().enumerate() {
        let v = &rig.vertices[id as usize];
        assert_eq!(p.positions[id as usize], v.position.map(f64::from));
        assert_eq!(n[i], v.normal.map(f64::from));
    }
}
fn render(
    worker: &ViewportWorker,
    path: &Path,
    prepared: NativeRig,
    generation: &mut u64,
) -> (Frame, Box<RenderObservation>) {
    *generation += 1;
    assert!(worker.request(RenderRequest {
        generation: *generation,
        model: path.to_path_buf(),
        clip: None,
        display: None,
        time: 0.,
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
fn compare(a: &(Frame, Box<RenderObservation>), b: &(Frame, Box<RenderObservation>)) {
    assert_eq!(a.1.view_projection, b.1.view_projection);
    assert_eq!(a.1.camera, b.1.camera);
    assert_eq!(a.1.vertices, b.1.vertices);
    assert_eq!(a.1.triangles, b.1.triangles);
    assert_eq!(
        a.0.rgba, b.0.rgba,
        "actual dense/compressed or reimported Vulkan pixels differ"
    );
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "guarded actual native Vulkan meshopt TRIANGLES/INDICES import/create/export qualification"]
fn actual_meshopt_index_dense_compressed_native_equivalence() {
    let fixture = PathBuf::from(
        std::env::var_os("M2M_MESHOPT_INDEX_FIXTURE_DIR").expect("M2M_MESHOPT_INDEX_FIXTURE_DIR"),
    );
    let manifest = std::fs::read(fixture.join("manifest.json")).unwrap();
    assert_eq!(sha(&manifest), MANIFEST);
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), CASES.len());
    let assets =
        Assets::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"))
            .unwrap();
    let temp = Scratch(std::env::temp_dir().join(format!(
            "m2m-meshopt-native-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&temp.0).unwrap();
    let worker = ViewportWorker::spawn();
    let mut generation = 0u64;
    let mut baseline = None;
    let mut baseline_export = None;
    for (i, (name, source_hash, stride)) in CASES.into_iter().enumerate() {
        let row = &manifest[i];
        assert_eq!(row["name"], name);
        assert_eq!(row["sha256"], source_hash);
        assert_eq!(row["decoder_sha"], ORACLE);
        assert_eq!(row["encoder_sha"], ENCODER);
        let path = fixture.join(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), source_hash);
        assert_eq!(row["bytes"].as_u64().unwrap() as usize, bytes.len());
        if row["compressed"].as_bool().unwrap() {
            let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let original: Value = serde_json::from_slice(&bytes[20..20 + length]).unwrap();
            let stream = &original["bufferViews"][2]["extensions"]["EXT_meshopt_compression"];
            assert_eq!(stream["mode"], row["mode"]);
            let at = length + 28 + stream["byteOffset"].as_u64().unwrap() as usize;
            let count = stream["byteLength"].as_u64().unwrap() as usize;
            assert_eq!(
                sha(&bytes[at..at + count]),
                row["compressed_stream_sha256"].as_str().unwrap()
            );
            assert_eq!(
                bytes[at],
                if row["mode"] == "TRIANGLES" {
                    0xe1
                } else {
                    0xd1
                }
            );
        }
        let rows = verify_raw(&bytes, row, stride);
        let model = ImportedModel::open(&path).unwrap();
        verify_canonical(&model, &rows, row);
        assert_eq!(std::fs::read(model.preview_path()).unwrap(), bytes);
        assert_eq!(model.stats.skins, 0);
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        verify_preview(&draft.preview, &rows, row);
        let frame = render(
            &worker,
            draft.model.preview_path(),
            NativeRig::new(draft.preview.clone()),
            &mut generation,
        );
        if i % 2 == 0 {
            baseline = Some(frame);
        } else {
            compare(baseline.as_ref().unwrap(), &frame);
        }
        draft.bind().unwrap();
        let full = draft.export_full_skin().unwrap();
        let mut reimport_frames = Vec::new();
        for suffix in ["glb", "gltf"] {
            let saved = temp.0.join(format!("fitted-{i}.{suffix}"));
            write_selected(&saved, &full).unwrap();
            let imported = ImportedModel::open(&saved).unwrap();
            verify_full(&imported, &draft.preview);
            let rig =
                SkinnedRig::load_bytes(&std::fs::read(imported.preview_path()).unwrap(), None)
                    .unwrap();
            verify_preview(&rig, &rows, row);
            reimport_frames.push(render(
                &worker,
                imported.preview_path(),
                NativeRig::new(rig),
                &mut generation,
            ));
        }
        compare(&reimport_frames[0], &reimport_frames[1]);
        if i % 2 == 0 {
            baseline_export = Some(reimport_frames);
        } else {
            for (a, b) in baseline_export
                .as_ref()
                .unwrap()
                .iter()
                .zip(&reimport_frames)
            {
                compare(a, b);
            }
        }
        println!(
            "{name} raw+Create+fitted GLB/glTF exact, Vulkan {}",
            sha(&baseline.as_ref().unwrap().0.rgba)
        );
        assert_eq!(sha(&std::fs::read(&path).unwrap()), source_hash);
    }
}

// Keep source container save separate from the full skin witness. It
// must not silently pair expanded offsets with the original physical BIN.
#[test]
#[ignore = "guarded meshopt direct source GLB/glTF storage preserving roundtrip"]
fn actual_meshopt_index_source_container_roundtrip() {
    let fixture = PathBuf::from(
        std::env::var_os("M2M_MESHOPT_INDEX_FIXTURE_DIR").expect("M2M_MESHOPT_INDEX_FIXTURE_DIR"),
    );
    let manifest = std::fs::read(fixture.join("manifest.json")).unwrap();
    assert_eq!(sha(&manifest), MANIFEST);
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), CASES.len());
    let temp = Scratch(std::env::temp_dir().join(format!(
            "m2m-meshopt-container-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&temp.0).unwrap();
    for (i, (name, source_hash, stride)) in CASES.into_iter().enumerate() {
        let row = &manifest[i];
        assert_eq!(row["name"], name);
        assert_eq!(row["sha256"], source_hash);
        assert_eq!(row["decoder_sha"], ORACLE);
        assert_eq!(row["encoder_sha"], ENCODER);
        let path = fixture.join(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), source_hash);
        if row["compressed"].as_bool().unwrap() {
            let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let original: Value = serde_json::from_slice(&bytes[20..20 + length]).unwrap();
            let stream = &original["bufferViews"][2]["extensions"]["EXT_meshopt_compression"];
            assert_eq!(stream["mode"], row["mode"]);
            let at = length + 28 + stream["byteOffset"].as_u64().unwrap() as usize;
            let count = stream["byteLength"].as_u64().unwrap() as usize;
            assert_eq!(
                sha(&bytes[at..at + count]),
                row["compressed_stream_sha256"].as_str().unwrap()
            );
            assert_eq!(
                bytes[at],
                if row["mode"] == "TRIANGLES" {
                    0xe1
                } else {
                    0xd1
                }
            );
        }
        let rows = verify_raw(&bytes, row, stride);
        // Direct save is not rigging export; preserve compressed storage and
        // its true physical BIN or refuse precisely, never serialize a
        // rewritten JSON bufferView against the original physical BIN.
        for suffix in ["glb", "gltf"] {
            let saved = temp.0.join(format!("source-{i}.{suffix}"));
            write_selected(&saved, &bytes).unwrap();
            if suffix == "glb" {
                assert_eq!(std::fs::read(&saved).unwrap(), bytes);
            }
            let model = ImportedModel::open(&saved).unwrap();
            verify_raw(&std::fs::read(model.preview_path()).unwrap(), row, stride);
            verify_canonical(&model, &rows, row);
        }
        assert_eq!(sha(&std::fs::read(&path).unwrap()), source_hash);
    }
}
