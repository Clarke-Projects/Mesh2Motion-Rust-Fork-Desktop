use m2m_rig_catalog::{
    props::{self, PropSide},
    SkeletonType,
};
use m2m_ui_gtk4::{
    catalog::Assets,
    props::{append, mount, PropRequest},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig};
use std::path::Path;
fn assets() -> Assets {
    Assets::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"))
        .unwrap()
}
#[test]
fn all_48_actual_bundled_prop_surfaces_bind_to_real_hands() {
    let a = assets();
    let defs = &props::shipped_props_catalog().unwrap().definitions;
    assert_eq!(defs.len(), 48);
    let mut failures = Vec::new();
    let mut passed = 0;
    for family in props::supported_skeleton_types() {
        let base = SkinnedRig::load(&a.path(&a.rig(family).model_file).unwrap(), None).unwrap();
        for d in defs {
            for side in [PropSide::Left, PropSide::Right] {
                let p = PropRequest::from_catalog(&a, family, side, &d.id).unwrap();
                let mut r = base.clone();
                let result = (|| -> Result<(), String> {
                    let (bone, _) = mount(&r, &p)?;
                    append(&mut r, &[p])?;
                    assert!(r.vertices.len() > base.vertices.len());
                    assert!(r.indices.len() > base.indices.len());
                    assert_eq!(r.joint_names, base.joint_names);
                    assert_eq!(r.inverse_bind, base.inverse_bind);
                    assert!(r.vertices[base.vertices.len()..]
                        .iter()
                        .all(|v| v.joints[0] as usize == bone
                            && v.weights == [1., 0., 0., 0.]
                            && v.position.iter().all(|v| v.is_finite())));
                    assert!(r.material_parts.len() > base.material_parts.len());
                    Ok(())
                })();
                match result {
                    Ok(()) => passed += 1,
                    Err(e) => failures.push(format!("{} {:?} {}: {e}", family.key(), side, d.id)),
                }
            }
        }
    }
    println!("Actual bundled prop surfaces: {passed}/192");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn actual_animated_hand_moves_attached_source_prop_without_changing_original_skin() {
    let a = assets();
    let family = SkeletonType::Human;
    let clips = a
        .clips(family, m2m_rig_catalog::PreviewTheme::Dark)
        .unwrap();
    let bow = clips.iter().find(|c| c.id == "Bow").unwrap();
    let mut r =
        SkinnedRig::load(&a.path(&a.rig(family).model_file).unwrap(), Some(&bow.file)).unwrap();
    let orig = r.vertices.len();
    let source = r.skin_matrices(0.);
    let request = PropRequest::from_catalog(&a, family, PropSide::Right, "Shovel").unwrap();
    let (bone, _) = mount(&r, &request).unwrap();
    append(&mut r, &[request]).unwrap();
    assert_eq!(r.skin_matrices(0.), source);
    let v = r.vertices[orig];
    let p = Mat4::from_array(r.skin_matrices(0.)[bone]).transform_point(v.position);
    let q = Mat4::from_array(r.skin_matrices(1.25)[bone]).transform_point(v.position);
    assert!(p.iter().zip(q).any(|(a, b)| (a - b).abs() > 1e-3));
    assert!(PropRequest::from_catalog(&a, SkeletonType::Fish, PropSide::Right, "Shovel").is_err());
}
#[test]
fn full_glb_preserves_all_48_static_prop_graphs_and_animated_skin() {
    use m2m_glb_scene::{decode, ImportLimits};
    let a = assets();
    let family = SkeletonType::Human;
    let base = std::fs::read(a.path(&a.rig(family).model_file).unwrap()).unwrap();
    let bow = a
        .clips(family, m2m_rig_catalog::PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let animated = m2m_ui_gtk4::display_export::export_mixed(
        &base,
        family.key(),
        &[("Bow".into(), std::fs::read(bow.file).unwrap(), None)],
    )
    .unwrap();
    let before = decode(&animated, &ImportLimits::default()).unwrap();
    let defs = &props::shipped_props_catalog().unwrap().definitions;
    let mut failures = Vec::new();
    let mut passed = 0;
    for d in defs {
        let p = PropRequest::from_catalog(&a, family, PropSide::Right, &d.id).unwrap();
        let source = decode(&std::fs::read(&p.asset).unwrap(), &ImportLimits::default()).unwrap();
        match m2m_ui_gtk4::props::append_to_export(&animated, &[p]) {
            Ok(bytes) => {
                let actual = decode(&bytes, &ImportLimits::default()).unwrap();
                assert_eq!(actual.scene().skins.len(), before.scene().skins.len());
                assert_eq!(actual.scene().clips.len(), before.scene().clips.len());
                assert_eq!(
                    actual.scene().meshes.len(),
                    before.scene().meshes.len() + source.scene().meshes.len()
                );
                assert_eq!(
                    actual.scene().images.len(),
                    before.scene().images.len() + source.scene().images.len()
                );
                assert_eq!(
                    actual
                        .scene()
                        .meshes
                        .iter()
                        .map(|m| m.morph_slots.len())
                        .sum::<usize>(),
                    before
                        .scene()
                        .meshes
                        .iter()
                        .map(|m| m.morph_slots.len())
                        .sum::<usize>()
                        + source
                            .scene()
                            .meshes
                            .iter()
                            .map(|m| m.morph_slots.len())
                            .sum::<usize>()
                );
                passed += 1;
            }
            Err(e) => failures.push(format!("{}: {e}", d.id)),
        }
    }
    println!("Actual full animated GLB prop graphs: {passed}/48");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Actual committed procedural prop source, converted in a private test copy to
/// sparse storage. Keep POSITION's signed zeros as authored; the morph delta
/// uses a real dense base with only its nonzero rows supplied by sparse values.
fn sparse_prop_fixture(dense: &[u8], duplicate_index: bool) -> Vec<u8> {
    use serde_json::{json, Value};
    let parsed = m2m_glb::parse_glb(dense).unwrap();
    let mut doc = parsed.json().clone();
    let bin_header = 20 + u32::from_le_bytes(dense[12..16].try_into().unwrap()) as usize;
    assert_eq!(&dense[bin_header + 4..bin_header + 8], b"BIN\0");
    let mut bin = dense[bin_header + 8..].to_vec();
    let position = m2m_glb::read_buffer_view_bytes(&parsed, 0).unwrap();
    let morph = m2m_glb::read_buffer_view_bytes(&parsed, 4).unwrap();
    assert_eq!(position.len(), 48);
    assert_eq!(morph.len(), 48);
    assert_eq!(doc["accessors"][0]["count"], 4);
    assert_eq!(doc["accessors"][4]["count"], 4);

    fn view(doc: &mut Value, bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let id = views.len();
        views.push(json!({"buffer":0, "byteOffset":bin.len(), "byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        id
    }

    // No dense position base. Explicit row 0 preserves authored -0 bit.
    let index = view(
        &mut doc,
        &mut bin,
        &[0xa5; 4]
            .into_iter()
            .chain(if duplicate_index {
                [0, 1, 1, 3]
            } else {
                [0, 1, 2, 3]
            })
            .collect::<Vec<_>>(),
    );
    let values = view(
        &mut doc,
        &mut bin,
        &[0x3c; 4]
            .into_iter()
            .chain(position.iter().copied())
            .collect::<Vec<_>>(),
    );
    doc["accessors"][0]
        .as_object_mut()
        .unwrap()
        .remove("bufferView");
    doc["accessors"][0]["sparse"] = json!({
        "count":4,"indices":{"bufferView":index,"componentType":5121,"byteOffset":4},
        "values":{"bufferView":values,"byteOffset":4}
    });

    // A real dense morph base: leave exact rows 0,1, replace rows 2,3.
    let mut base_rows = morph.to_vec();
    base_rows[24..].fill(0);
    assert_ne!(&base_rows[24..], &morph[24..]);
    let base = view(&mut doc, &mut bin, &base_rows);
    let indices = view(
        &mut doc,
        &mut bin,
        &[0xa7; 4]
            .into_iter()
            .chain([2, 0, 3, 0])
            .collect::<Vec<_>>(),
    );
    let values = view(
        &mut doc,
        &mut bin,
        &[0x7c; 4]
            .into_iter()
            .chain(morph[24..].iter().copied())
            .collect::<Vec<_>>(),
    );
    doc["accessors"][4]["bufferView"] = json!(base);
    doc["accessors"][4]["sparse"] = json!({
        "count":2,"indices":{"bufferView":indices,"componentType":5123,"byteOffset":4},
        "values":{"bufferView":values,"byteOffset":4}
    });

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut json = serde_json::to_vec(&doc).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut output = b"glTF".to_vec();
    output.extend(2u32.to_le_bytes());
    output.extend(
        u32::try_from(28 + json.len() + bin.len())
            .unwrap()
            .to_le_bytes(),
    );
    output.extend(u32::try_from(json.len()).unwrap().to_le_bytes());
    output.extend(b"JSON");
    output.extend(json);
    output.extend(u32::try_from(bin.len()).unwrap().to_le_bytes());
    output.extend(b"BIN\0");
    output.extend(bin);
    output
}

fn assert_accessor_rows(a: &m2m_glb::Glb, ai: usize, b: &m2m_glb::Glb, bi: usize) {
    use m2m_glb::{read_accessor, Accessor};
    match (read_accessor(a, ai).unwrap(), read_accessor(b, bi).unwrap()) {
        (Accessor::Float(a), Accessor::Float(b)) => {
            assert!(a
                .iter()
                .map(|x| x.to_bits())
                .eq(b.iter().map(|x| x.to_bits())));
        }
        (Accessor::U8(a), Accessor::U8(b)) => assert_eq!(a, b),
        (Accessor::U16(a), Accessor::U16(b)) => assert_eq!(a, b),
        (Accessor::U32(a), Accessor::U32(b)) => assert_eq!(a, b),
        _ => panic!("prop export changed accessor component representation"),
    }
}

fn assert_prop_storage_rebased(host: &m2m_glb::Glb, source: &m2m_glb::Glb, output: &m2m_glb::Glb) {
    let vbase = host.json()["bufferViews"].as_array().unwrap().len();
    let abase = host.json()["accessors"].as_array().unwrap().len();
    let source_views = source.json()["bufferViews"].as_array().unwrap();
    let source_accessors = source.json()["accessors"].as_array().unwrap();
    // Original host input storage remains untouched and prop source view bytes
    // are identical. In particular no normalized integer bits or signed zeros
    // are lost through a float conversion when re-encoding.
    for i in 0..vbase {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(host, i).unwrap(),
            m2m_glb::read_buffer_view_bytes(output, i).unwrap()
        );
    }
    for i in 0..source_views.len() {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(source, i).unwrap(),
            m2m_glb::read_buffer_view_bytes(output, vbase + i).unwrap()
        );
    }
    for (i, accessor) in source_accessors.iter().enumerate() {
        let mut expected = accessor.clone();
        let shifted = |value: &mut serde_json::Value| {
            let old = value.as_u64().unwrap();
            *value = serde_json::json!(old + vbase as u64);
        };
        if let Some(view) = expected.get_mut("bufferView") {
            shifted(view);
        }
        if let Some(sparse) = expected.get_mut("sparse") {
            shifted(&mut sparse["indices"]["bufferView"]);
            shifted(&mut sparse["values"]["bufferView"]);
        }
        assert_eq!(expected, output.json()["accessors"][abase + i]);
        assert_accessor_rows(source, i, output, abase + i);
    }
}

#[test]
fn actual_dense_and_sparse_morph_prop_exports_preserve_source_storage_and_host() {
    use m2m_glb_scene::{decode, ImportLimits};
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!(
        "m2m-sparse-prop-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    let temp = Scratch(path);

    let dense = include_bytes!("../../m2m-fbx-transfer/tests/fixtures/static-morph-nonzero.glb");
    let sparse = sparse_prop_fixture(dense, false);
    let dense_path = temp.0.join("dense.glb");
    let sparse_path = temp.0.join("sparse.glb");
    fs::write(&dense_path, dense).unwrap();
    fs::write(&sparse_path, &sparse).unwrap();

    let a = assets();
    let family = SkeletonType::Human;
    let base = fs::read(a.path(&a.rig(family).model_file).unwrap()).unwrap();
    let bow = a
        .clips(family, m2m_rig_catalog::PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let animated = m2m_ui_gtk4::display_export::export_mixed(
        &base,
        family.key(),
        &[("Bow".into(), fs::read(bow.file).unwrap(), None)],
    )
    .unwrap();
    let host = m2m_glb::parse_glb(&animated).unwrap();
    let host_scene = decode(&animated, &ImportLimits::default()).unwrap();

    let dense_prop = m2m_glb::parse_glb(dense).unwrap();
    let sparse_prop = m2m_glb::parse_glb(&sparse).unwrap();
    for i in 0..dense_prop.json()["accessors"].as_array().unwrap().len() {
        assert_accessor_rows(&dense_prop, i, &sparse_prop, i);
    }
    let request = PropRequest::from_catalog(&a, family, PropSide::Right, "Shovel").unwrap();
    // Private fixture path override only, no catalog or user profile mutation.
    let mut dense_request = request.clone();
    dense_request.asset = dense_path.clone();
    let mut sparse_request = request.clone();
    sparse_request.asset = sparse_path.clone();
    let dense_bytes = m2m_ui_gtk4::props::append_to_export(&animated, &[dense_request]).unwrap();
    let sparse_bytes = m2m_ui_gtk4::props::append_to_export(&animated, &[sparse_request]).unwrap();
    let dense_output = m2m_glb::parse_glb(&dense_bytes).unwrap();
    let sparse_output = m2m_glb::parse_glb(&sparse_bytes).unwrap();

    assert_prop_storage_rebased(&host, &dense_prop, &dense_output);
    assert_prop_storage_rebased(&host, &sparse_prop, &sparse_output);
    for key in ["meshes", "nodes", "materials", "skins", "animations"] {
        assert_eq!(dense_output.json()[key], sparse_output.json()[key]);
    }
    for key in ["skins", "animations"] {
        assert_eq!(host.json()[key], sparse_output.json()[key]);
    }
    let dense_scene = decode(&dense_bytes, &ImportLimits::default()).unwrap();
    let sparse_scene = decode(&sparse_bytes, &ImportLimits::default()).unwrap();
    for scene in [dense_scene.scene(), sparse_scene.scene()] {
        assert_eq!(scene.skins.len(), host_scene.scene().skins.len());
        assert_eq!(scene.clips.len(), host_scene.scene().clips.len());
        assert_eq!(scene.meshes.len(), host_scene.scene().meshes.len() + 1);
        let mesh = scene.meshes.last().unwrap();
        assert_eq!(mesh.default_morph_weights, Some(vec![0.25, 0.75]));
        assert_eq!(
            mesh.morph_slots
                .iter()
                .map(|s| s.name.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("BendCorner"), Some("WidenEdge")]
        );
    }
    let p = dense_scene.scene().primitives.last().unwrap();
    let q = sparse_scene.scene().primitives.last().unwrap();
    assert_eq!(p.positions, q.positions);
    assert_eq!(p.triangles, q.triangles);
    assert_eq!(p.corner_to_position, q.corner_to_position);
    assert_eq!(p.corner_normals, q.corner_normals);
    assert_eq!(p.morph_targets.len(), 2);
    assert_eq!(p.morph_targets.len(), q.morph_targets.len());
    for (p, q) in p.morph_targets.iter().zip(&q.morph_targets) {
        assert_eq!(p.position_deltas, q.position_deltas);
        assert_eq!(p.corner_normal_deltas, q.corner_normal_deltas);
        assert_eq!(p.corner_tangent_deltas, q.corner_tangent_deltas);
    }
    assert_eq!(fs::read(&dense_path).unwrap(), dense.as_slice());
    assert_eq!(fs::read(&sparse_path).unwrap(), sparse);

    // Direct export route must not weaken strict input admission.
    let bad = sparse_prop_fixture(dense, true);
    let bad_path = temp.0.join("duplicate-index.glb");
    fs::write(&bad_path, &bad).unwrap();
    let mut bad_request = request;
    bad_request.asset = bad_path.clone();
    let refusal = m2m_ui_gtk4::props::append_to_export(&animated, &[bad_request]).unwrap_err();
    assert!(refusal.contains("sparse indices"), "{refusal}");
    assert_eq!(fs::read(&bad_path).unwrap(), bad);
}

#[test]
#[ignore = "guarded independent compressed static morph prop fixture"]
fn actual_compressed_morph_prop_preserves_host_and_source_views() {
    use m2m_ui_gtk4::display_adjustment::sha;
    let directory = std::path::PathBuf::from(
        std::env::var_os("M2M_MESHOPT_PROP_FIXTURE_DIR").expect("M2M_MESHOPT_PROP_FIXTURE_DIR"),
    );
    let manifest = std::fs::read(directory.join("manifest.json")).unwrap();
    assert_eq!(
        sha(&manifest),
        "7b084e2acd916f30b30056585d6212f17f0d104a6886843c48159551c80a0364"
    );
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest.as_array().unwrap().len(), 1);
    assert_eq!(
        manifest[0]["receipts"][0]["decodedSha256"],
        "d46d436afbe4b80a907e3b4df442b0d3ab774756c2b85b96c5de310104b4593e"
    );
    let a = assets();
    let family = SkeletonType::Human;
    let base = std::fs::read(a.path(&a.rig(family).model_file).unwrap()).unwrap();
    let bow = a
        .clips(family, m2m_rig_catalog::PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let animated = m2m_ui_gtk4::display_export::export_mixed(
        &base,
        family.key(),
        &[("Bow".into(), std::fs::read(bow.file).unwrap(), None)],
    )
    .unwrap();
    let host = m2m_glb::parse_glb(&animated).unwrap();
    let req = PropRequest::from_catalog(&a, family, PropSide::Right, "Shovel").unwrap();
    let mut previous = None;
    for (name, expected) in [
        (
            "static-morph-prop-dense.glb",
            "b34fab8156984172b6fbb8cef4f47b1a6bad29199b7d13f4045947ca09cf66c3",
        ),
        (
            "static-morph-prop-compressed.glb",
            "258e0199ac4f9ca66320f3e8cd4a8cf407f564946ddc4f32562a0cb91a379304",
        ),
    ] {
        let path = directory.join(name);
        let source = std::fs::read(&path).unwrap();
        assert_eq!(sha(&source), expected);
        let parsed = m2m_glb::parse_glb_strict(&source, &Default::default()).unwrap();
        let mut request = req.clone();
        request.asset = path.clone();
        let output = m2m_ui_gtk4::props::append_to_export(&animated, &[request]).unwrap();
        let output = m2m_glb::parse_glb_strict(&output, &Default::default()).unwrap();
        assert_prop_storage_rebased(&host, &parsed, &output);
        assert_eq!(host.json()["skins"], output.json()["skins"]);
        assert_eq!(host.json()["animations"], output.json()["animations"]);
        let graph = ["meshes", "nodes", "materials", "skins", "animations"]
            .map(|k| output.json()[k].clone());
        if let Some(old) = &previous {
            assert_eq!(old, &graph);
        }
        previous = Some(graph);
        assert_eq!(std::fs::read(&path).unwrap(), source);
    }
}
