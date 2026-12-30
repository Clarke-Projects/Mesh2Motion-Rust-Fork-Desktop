//! Guarded real native Vulkan meshopt OCTAHEDRAL dense/compressed witness.
//! Every fixture and independent Three oracle is hash-pinned. No user asset.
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

const MANIFEST: &str = "8c85ad70b0c09de7722c0002a3ea8398e36c197f9113e184123bdc2d23816eb1";
const ORACLE: &str = "d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19";
const INDEX: [u32; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 0];
const CASES: [(&str, &str, usize); 8] = [
    (
        "oct-s4-b8-dense.glb",
        "402e96e2a8084fc51b6cdf48eed9d9a906a9d162a386e7ecd1f9b1fac7e75717",
        4,
    ),
    (
        "oct-s4-b8-compressed.glb",
        "88022a0acb169dd3108216d0e0b9313baf011d9694e5d2ed2ac5c74904a52791",
        4,
    ),
    (
        "oct-s4-b5-dense.glb",
        "76dee003b51c42995ba3c7da71c5b9cda252d56329aff9b8ada653c41f94f78c",
        4,
    ),
    (
        "oct-s4-b5-compressed.glb",
        "3e52c826b2be2a04f6d8d15e9e4f12597fb90774980774e4fe74996275db4e54",
        4,
    ),
    (
        "oct-s8-b16-dense.glb",
        "d9d4bc7a1a44a3c6c511ffaa8d0c3d2040c481d897bd6442530aae8596d82c14",
        8,
    ),
    (
        "oct-s8-b16-compressed.glb",
        "c39509078fa3c8bca62b52a09eb38d97d4704f0a12b6d19bdc87f4c84632ee78",
        8,
    ),
    (
        "oct-s8-b12-dense.glb",
        "f261d02f93c49509bcba1715c361381f9bc9de4ea5e3d71d20833f9b0e0d3cca",
        8,
    ),
    (
        "oct-s8-b12-compressed.glb",
        "232eab5d5aa471463e1fe40008d78bba7ff9b43cbe427b7a6467941d301dbdbe",
        8,
    ),
];
fn scene(model: &ImportedModel) -> &ValidatedScene {
    let SourceScene::Glb(scene) = &model.source else {
        panic!("expected actual GLB ingress");
    };
    scene
}
fn verify_raw(bytes: &[u8], row: &Value, stride: usize) -> Vec<[f32; 4]> {
    let glb = m2m_glb::parse_glb_strict(bytes, &m2m_glb::StrictLimits::default()).unwrap();
    let expected = row["expected_decoded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_i64().unwrap() as i32)
        .collect::<Vec<_>>();
    let raw = m2m_glb::read_buffer_view_bytes(&glb, 2).unwrap();
    let values = if stride == 4 {
        raw.iter().map(|b| i32::from(*b as i8)).collect::<Vec<_>>()
    } else {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|b| i32::from(i16::from_le_bytes(*b)))
            .collect()
    };
    // These pinned rows matched the scalar filter exactly in independent
    // f32 emulation. General codec conformance allows ±1 XYZ, but this
    // actual dense/compressed witness must not hide a changed row or W.
    assert_eq!(values, expected);
    assert_eq!(
        glb.json()["accessors"][2]["componentType"],
        if stride == 4 { 5120 } else { 5122 }
    );
    assert_eq!(glb.json()["accessors"][3]["normalized"], true);
    let tangents = m2m_glb::read_accessor(&glb, 3).unwrap();
    let normals = m2m_glb::read_accessor(&glb, 2).unwrap();
    let scale = if stride == 4 { 127. } else { 32767. };
    let rows = values
        .as_chunks::<4>()
        .0
        .iter()
        .map(|r| r.map(|v| (v as f32 / scale).max(-1.)))
        .collect::<Vec<_>>();
    for (i, t) in rows.iter().enumerate() {
        assert_eq!(tangents.float4(i).unwrap(), *t);
        assert_eq!(normals.float3(i).unwrap(), [t[0], t[1], t[2]]);
        assert_eq!(t[3].abs(), 1.);
    }
    let indices = m2m_glb::read_accessor(&glb, 1).unwrap();
    assert_eq!(
        (0..indices.len())
            .map(|i| indices.index(i).unwrap())
            .collect::<Vec<_>>(),
        INDEX
    );
    rows
}
fn verify_canonical(model: &ImportedModel, rows: &[[f32; 4]]) {
    let s = scene(model).scene();
    assert_eq!(s.primitives.len(), 1);
    let p = &s.primitives[0];
    assert_eq!(p.positions.len(), 8);
    assert_eq!(p.corner_to_position, INDEX);
    assert_eq!(p.triangles.len(), 3);
    let n = p.corner_normals.as_ref().expect("authored normals dropped");
    let t = p
        .corner_tangents
        .as_ref()
        .expect("authored tangents dropped");
    assert_eq!(n.len(), INDEX.len());
    assert_eq!(t.len(), INDEX.len());
    for (i, &id) in INDEX.iter().enumerate() {
        let want = rows[id as usize].map(f64::from);
        assert_eq!(n[i], [want[0], want[1], want[2]]);
        assert_eq!(t[i], want);
    }
}
fn normalize(row: [f32; 4]) -> [f32; 4] {
    let n = row[..3]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    [
        (f64::from(row[0]) / n) as f32,
        (f64::from(row[1]) / n) as f32,
        (f64::from(row[2]) / n) as f32,
        row[3],
    ]
}
fn verify_preview(rig: &SkinnedRig, rows: &[[f32; 4]]) {
    assert_eq!(rig.vertices.len(), INDEX.len());
    assert_eq!(rig.indices.len(), INDEX.len());
    for (vertex, &id) in rig.vertices.iter().zip(&INDEX) {
        let want = normalize(rows[id as usize]);
        assert!(vertex
            .normal
            .iter()
            .zip(want)
            .all(|(a, b)| (a - b).abs() < 2e-6));
        assert!(vertex.tangent[..3]
            .iter()
            .zip(want)
            .all(|(a, b)| (a - b).abs() < 2e-6));
        assert_eq!(vertex.tangent[3], want[3]);
    }
}
fn verify_full(model: &ImportedModel, rig: &SkinnedRig) {
    let s = scene(model).scene();
    assert!(!s.bindings.is_empty(), "fitted skin was lost");
    let p = &s.primitives[0];
    let n = p.corner_normals.as_ref().expect("normal export dropped");
    let t = p.corner_tangents.as_ref().expect("tangent export dropped");
    assert_eq!(p.positions.len(), rig.vertices.len());
    assert_eq!(n.len(), rig.vertices.len());
    assert_eq!(t.len(), rig.vertices.len());
    for (i, &id) in p.corner_to_position.iter().enumerate() {
        let v = &rig.vertices[id as usize];
        assert!(p.positions[id as usize]
            .iter()
            .zip(v.position)
            .all(|(a, b)| (a - f64::from(b)).abs() < 2e-6));
        assert!(n[i]
            .iter()
            .zip(v.normal)
            .all(|(a, b)| (a - f64::from(b)).abs() < 2e-6));
        assert!(t[i]
            .iter()
            .zip(v.tangent)
            .all(|(a, b)| (a - f64::from(b)).abs() < 2e-6));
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
#[ignore = "guarded actual native Vulkan meshopt OCTAHEDRAL import/create/export qualification"]
fn actual_meshopt_octahedral_dense_compressed_native_equivalence() {
    let fixture = PathBuf::from(
        std::env::var_os("M2M_MESHOPT_OCT_FIXTURE_DIR").expect("M2M_MESHOPT_OCT_FIXTURE_DIR"),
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
        assert_eq!(row["source_codec_sha256"], ORACLE);
        let path = fixture.join(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), source_hash);
        assert_eq!(row["bytes"].as_u64().unwrap() as usize, bytes.len());
        let rows = verify_raw(&bytes, row, stride);
        let model = ImportedModel::open(&path).unwrap();
        verify_canonical(&model, &rows);
        assert_eq!(std::fs::read(model.preview_path()).unwrap(), bytes);
        assert_eq!(model.stats.skins, 0);
        let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        verify_preview(&draft.preview, &rows);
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
            verify_preview(&rig, &rows);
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
fn actual_meshopt_octahedral_source_container_roundtrip() {
    let fixture = PathBuf::from(
        std::env::var_os("M2M_MESHOPT_OCT_FIXTURE_DIR").expect("M2M_MESHOPT_OCT_FIXTURE_DIR"),
    );
    let manifest = std::fs::read(fixture.join("manifest.json")).unwrap();
    assert_eq!(sha(&manifest), MANIFEST);
    let manifest: Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), CASES.len());
    let temp = Scratch(
        std::env::temp_dir().join(format!(
            "m2m-meshopt-container-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )),
    );
    std::fs::create_dir(&temp.0).unwrap();
    for (i, (name, source_hash, stride)) in CASES.into_iter().enumerate() {
        let row = &manifest[i];
        assert_eq!(row["name"], name);
        assert_eq!(row["sha256"], source_hash);
        assert_eq!(row["source_codec_sha256"], ORACLE);
        let path = fixture.join(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(sha(&bytes), source_hash);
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
            verify_canonical(&model, &rows);
        }
        assert_eq!(sha(&std::fs::read(&path).unwrap()), source_hash);
    }
}
