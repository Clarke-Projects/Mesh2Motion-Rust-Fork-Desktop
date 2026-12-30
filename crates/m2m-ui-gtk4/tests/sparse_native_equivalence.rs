use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_scene::{ClipId, NodeId, ValidatedScene};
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

fn fixture_path(root: &Path, committed: &Path, oracle: &Value) -> PathBuf {
    // Never open the absolute source paths recorded in the oracle: resolve
    // only their known basenames against the selected fixture directories.
    let name = Path::new(oracle.as_str().unwrap()).file_name().unwrap();
    let generated = root.join(name);
    if generated.is_file() {
        generated
    } else {
        committed.join(name)
    }
}
fn raw_rows(glb: &m2m_glb::Glb, index: usize) -> Vec<u8> {
    use m2m_glb::Accessor;
    match m2m_glb::read_accessor(glb, index).unwrap() {
        Accessor::Float(v) => v.into_iter().flat_map(f32::to_le_bytes).collect(),
        Accessor::U8(v) => v,
        Accessor::U16(v) => v.into_iter().flat_map(u16::to_le_bytes).collect(),
        Accessor::U32(v) => v.into_iter().flat_map(u32::to_le_bytes).collect(),
    }
}
fn verify_raw(bytes: &[u8], raw_hashes: &Value) {
    let doc = m2m_glb::parse_glb(bytes).unwrap();
    let hashes = raw_hashes.as_array().unwrap();
    assert_eq!(
        doc.json()["accessors"].as_array().unwrap().len(),
        hashes.len()
    );
    for (i, expected) in hashes.iter().enumerate() {
        assert_eq!(
            sha(&raw_rows(&doc, i)),
            expected.as_str().unwrap(),
            "raw accessor {i}"
        );
    }
}
fn scene(model: &ImportedModel) -> &ValidatedScene {
    let SourceScene::Glb(scene) = &model.source else {
        panic!("expected actual GLB ingress");
    };
    scene
}
fn xyz(v: &Value) -> [f64; 3] {
    std::array::from_fn(|i| v[i].as_f64().unwrap())
}
fn same_point(a: [f64; 3], b: [f64; 3]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 3e-6)
}
fn verify_defaults(scene: &ValidatedScene, oracle: &Value, expanded_export: bool) {
    let s = scene.scene();
    let node = NodeId::new(s.nodes.iter().position(|n| n.instance.is_some()).unwrap() as u32);
    let ins = s.nodes[node.index()].instance.as_ref().unwrap();
    let mesh = &s.meshes[ins.mesh.index()];
    let expected_weights = oracle["default_morph_weights"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        scene.morph_weights(node).unwrap().unwrap(),
        expected_weights
    );
    let expected_positions = oracle["positions"].as_array().unwrap();
    let expected_targets = oracle["morph_targets"].as_array().unwrap();
    let expected_defaults = oracle["default_morphed_positions"].as_array().unwrap();
    let mut count = 0;
    for &p_id in &mesh.primitives {
        let p = &s.primitives[p_id.index()];
        assert_eq!(p.morph_targets.len(), expected_targets.len());
        if !expanded_export {
            assert_eq!(p.positions.len(), expected_positions.len());
        }
        for (i, &position) in p.positions.iter().enumerate() {
            let index = if expanded_export {
                expected_positions
                    .iter()
                    .position(|v| same_point(position, xyz(v)))
                    .unwrap()
            } else {
                i
            };
            assert!(same_point(position, xyz(&expected_positions[index])));
            let actual = scene.morph_point(node, p_id, i).unwrap();
            assert!(
                same_point(actual, xyz(&expected_defaults[index])),
                "default morph mismatch {actual:?}"
            );
            for (slot, target) in p.morph_targets.iter().enumerate() {
                assert!(same_point(
                    target.position_deltas.as_ref().unwrap()[i],
                    xyz(&expected_targets[slot]["POSITION"][index])
                ));
            }
            count += 1;
        }
        // Direction deltas survive authored import. For the export, compare
        // equivalent dense/sparse expanded direction rows separately below.
        if !expanded_export {
            for (slot, target) in p.morph_targets.iter().enumerate() {
                if let Some(normals) = &target.corner_normal_deltas {
                    for (i, &n) in normals.iter().enumerate() {
                        let source_index = p.corner_to_position[i] as usize;
                        assert!(same_point(
                            n,
                            xyz(&expected_targets[slot]["NORMAL"][source_index])
                        ));
                    }
                }
            }
        }
    }
    assert_eq!(count, if expanded_export { 6 } else { 4 });
}
fn compare_shapes(a: &ValidatedScene, b: &ValidatedScene) {
    assert_eq!(a.scene().primitives.len(), b.scene().primitives.len());
    for (a, b) in a.scene().primitives.iter().zip(&b.scene().primitives) {
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.corner_to_position, b.corner_to_position);
        assert_eq!(a.triangles, b.triangles);
        assert_eq!(a.corner_normals, b.corner_normals);
        assert_eq!(a.morph_targets.len(), b.morph_targets.len());
        for (a, b) in a.morph_targets.iter().zip(&b.morph_targets) {
            assert_eq!(a.position_deltas, b.position_deltas);
            assert_eq!(a.corner_normal_deltas, b.corner_normal_deltas);
            assert_eq!(a.corner_tangent_deltas, b.corner_tangent_deltas);
        }
    }
}
fn render(
    worker: &ViewportWorker,
    model: &Path,
    prepared: NativeRig,
    times: &[f32],
    generation: &mut u64,
) -> Vec<(Frame, Box<RenderObservation>)> {
    let mut results: Vec<(Frame, Box<RenderObservation>)> = Vec::new();
    for &time in times {
        *generation += 1;
        let request = RenderRequest {
            generation: *generation,
            model: model.to_path_buf(),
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
            prepared: Some(prepared.clone()),
            props: vec![],
        };
        assert!(worker.request(request));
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
                .filter(|pixel| pixel[3] > 0)
                .count()
                > 100,
            "empty render"
        );
        if let Some((_, first)) = results.first() {
            assert_eq!(
                first.geometry_uploads, result.1.geometry_uploads,
                "seek must retain resident morph geometry"
            );
        }
        println!(
            "{} time={time} rgba={}",
            model.display(),
            sha(&result.0.rgba)
        );
        results.push(result);
    }
    results
}
fn compare_frames(a: &[(Frame, Box<RenderObservation>)], b: &[(Frame, Box<RenderObservation>)]) {
    assert_eq!(a.len(), b.len());
    for ((a, ao), (b, bo)) in a.iter().zip(b) {
        assert_eq!(ao.view_projection, bo.view_projection);
        assert_eq!(ao.camera, bo.camera);
        assert_eq!(ao.camera_target, bo.camera_target);
        assert_eq!(ao.vertices, bo.vertices);
        assert_eq!(ao.triangles, bo.triangles);
        assert_eq!(ao.bone_names, bo.bone_names);
        assert!(
            a.rgba == b.rgba,
            "pixel mismatch time {}: {} vs {}",
            ao.time,
            sha(&a.rgba),
            sha(&b.rgba)
        );
    }
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "guarded actual native GTK viewport Vulkan sparse/dense qualification; external fixture directory required"]
fn actual_native_sparse_dense_import_playback_and_export_equivalence() {
    let fixture =
        PathBuf::from(std::env::var_os("M2M_SPARSE_FIXTURE_DIR").expect("M2M_SPARSE_FIXTURE_DIR"));
    let committed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../m2m-fbx-transfer/tests/fixtures");
    let oracle: Value =
        serde_json::from_slice(&std::fs::read(fixture.join("oracle.json")).unwrap()).unwrap();
    let assets =
        Assets::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"))
            .unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let representative = clips.iter().find(|c| c.id == "Idle_A").unwrap_or(&clips[0]);
    let scratch = Scratch(std::env::temp_dir().join(format!(
            "m2m-sparse-native-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&scratch.0).unwrap();
    let worker = ViewportWorker::spawn();
    let mut generation = 0u64;
    let cases = oracle["comparisons"].as_array().unwrap();
    assert_eq!(cases.len(), 4);
    for (case_index, case) in cases.iter().enumerate() {
        let dense = fixture_path(&fixture, &committed, &case["baseline"]);
        let sparse = fixture_path(&fixture, &committed, &case["sparse"]);
        let paths = [dense, sparse];
        let mut imported = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            let bytes = std::fs::read(path).unwrap();
            let key = if i == 0 {
                "baseline_sha256"
            } else {
                "sparse_sha256"
            };
            assert_eq!(sha(&bytes), case[key].as_str().unwrap());
            verify_raw(&bytes, &case["raw_accessor_shas"]);
            let model = ImportedModel::open(path).unwrap();
            assert_eq!(std::fs::read(model.preview_path()).unwrap(), bytes);
            verify_defaults(scene(&model), case, false);
            imported.push(model);
        }
        assert_eq!(imported[0].stats, imported[1].stats);
        compare_shapes(scene(&imported[0]), scene(&imported[1]));
        let skinned = imported[0].stats.skins > 0;
        if skinned {
            assert_eq!(imported[0].bones().unwrap(), imported[1].bones().unwrap());
        } else {
            for model in &imported {
                assert!(model.bones().unwrap_err().contains("no actual skin joints"));
            }
        }
        let mut frames = Vec::new();
        let mut exported = Vec::new();
        let mut reimport_frames = Vec::new();
        let mut sampled = Vec::new();
        for (i, model) in imported.into_iter().enumerate() {
            let path = &paths[i];
            let (bytes, times, rendered) = if skinned {
                let owner = NativeRetarget::open(&assets, path, representative).unwrap();
                let authored = owner
                    .source_animation
                    .as_ref()
                    .expect("actual original source animation route");
                let initial = SkinnedRig::load_animated_morph_bytes(authored.bytes()).unwrap();
                assert_ne!(
                    initial.pose_at(0.).unwrap(),
                    initial.pose_at(authored.duration / 2.).unwrap()
                );
                let dt = authored.duration;
                let times = [
                    0.,
                    (dt / 4.) as f32,
                    (dt / 2.) as f32,
                    (dt * 0.75) as f32,
                    dt as f32,
                    (dt / 2.) as f32,
                ];
                let source_scene = scene(&owner.model);
                let binding = &source_scene.scene().bindings[0];
                let node = source_scene.scene().clips[0]
                    .channels
                    .iter()
                    .find(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
                    .unwrap()
                    .node;
                let primitive = source_scene.scene().meshes[binding.mesh.index()].primitives[0];
                let mut values = Vec::new();
                for &t in &times {
                    let t = f64::from(t).min(dt);
                    values.push((
                        source_scene
                            .sample_morph_weights(ClipId::new(0), node, t)
                            .unwrap(),
                        (0..4)
                            .map(|p| {
                                source_scene
                                    .morph_point_at(ClipId::new(0), node, primitive, p, t)
                                    .unwrap()
                            })
                            .collect::<Vec<_>>(),
                        initial.pose_at(t).unwrap(),
                    ));
                }
                sampled.push(values);
                let f = render(
                    &worker,
                    owner.model.preview_path(),
                    authored.prepared.clone(),
                    &times,
                    &mut generation,
                );
                assert!(
                    f[0].0.rgba != f[2].0.rgba,
                    "authored animation did not change pixels"
                );
                assert!(f[2].0.rgba == f[5].0.rgba, "repeat seek drift");
                let bytes = authored.bytes().to_vec();
                assert_eq!(bytes, std::fs::read(path).unwrap());
                (bytes, times.to_vec(), f)
            } else {
                let mut draft = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
                let f = render(
                    &worker,
                    draft.model.preview_path(),
                    NativeRig::new(draft.preview.clone()),
                    &[0.],
                    &mut generation,
                );
                draft.bind().unwrap();
                (draft.export_full_skin().unwrap(), vec![0.], f)
            };
            frames.push(rendered);
            // Same actual save entry as the native tabs, both GLB and contained glTF.
            let glb = scratch.0.join(format!("{case_index}-{i}.glb"));
            let gltf = scratch.0.join(format!("{case_index}-{i}.gltf"));
            write_selected(&glb, &bytes).unwrap();
            write_selected(&gltf, &bytes).unwrap();
            assert_eq!(std::fs::read(&glb).unwrap(), bytes);
            let glb_import = ImportedModel::open(&glb).unwrap();
            let gltf_import = ImportedModel::open(&gltf).unwrap();
            compare_shapes(scene(&glb_import), scene(&gltf_import));
            verify_defaults(scene(&glb_import), case, !skinned);
            verify_defaults(scene(&gltf_import), case, !skinned);
            if skinned {
                let contained = std::fs::read(gltf_import.preview_path()).unwrap();
                verify_raw(&contained, &case["raw_accessor_shas"]);
                let owner = NativeRetarget::open(&assets, &gltf, representative).unwrap();
                let f = render(
                    &worker,
                    owner.model.preview_path(),
                    owner.source_animation.as_ref().unwrap().prepared.clone(),
                    &times,
                    &mut generation,
                );
                compare_frames(&frames[i], &f);
                reimport_frames.push(f);
            } else {
                let contained = std::fs::read(gltf_import.preview_path()).unwrap();
                let rig = SkinnedRig::load_bytes(&contained, None).unwrap();
                reimport_frames.push(render(
                    &worker,
                    gltf_import.preview_path(),
                    NativeRig::new(rig),
                    &times,
                    &mut generation,
                ));
            }
            exported.push(glb_import);
            assert_eq!(
                sha(&std::fs::read(path).unwrap()),
                case[if i == 0 {
                    "baseline_sha256"
                } else {
                    "sparse_sha256"
                }]
                .as_str()
                .unwrap(),
                "input mutated"
            );
        }
        compare_frames(&frames[0], &frames[1]);
        compare_frames(&reimport_frames[0], &reimport_frames[1]);
        compare_shapes(scene(&exported[0]), scene(&exported[1]));
        if skinned {
            assert_eq!(
                sampled[0], sampled[1],
                "morph weights, points and bone matrices differ"
            );
        }
    }
    worker.shutdown().unwrap();
}
