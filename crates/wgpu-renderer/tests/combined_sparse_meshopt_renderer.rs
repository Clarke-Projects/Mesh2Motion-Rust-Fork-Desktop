//! Guarded renderer-only Vulkan source animation equivalence. Does not link
//! GTK, create a viewport worker or exercise import/retarget UI ownership.
//! Synthetic fixtures are hash-pinned; Linux guarded gate uses sha256sum for
//! test-only hashing rather than adding a renderer dependency.
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    BackendKind, Frame, OffscreenRenderer, RendererConfig, SkinnedRig,
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
};
const MANIFEST: &str = "91f7ef611a345f100ddb1637b2005391e1d8475997b06c28de7acd2a848c04d0";
const ENCODER: &str = "1838ec71953c9008ad2eb06bb2ab34c588e3403ed7db2206420b72dcdef208cd";
const DECODER: &str = "d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19";
fn sha_file(path: &Path) -> String {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("guarded Linux sha256sum available");
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}
fn fixture() -> (PathBuf, Value) {
    let root = PathBuf::from(
        std::env::var_os("M2M_COMBINED_SPARSE_FIXTURE_DIR")
            .expect("M2M_COMBINED_SPARSE_FIXTURE_DIR"),
    );
    let path = root.join("manifest.json");
    assert_eq!(sha_file(&path), MANIFEST);
    let manifest: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(manifest["encoderSha256"], ENCODER);
    assert_eq!(manifest["decoderSha256"], DECODER);
    assert_eq!(manifest["cases"].as_array().unwrap().len(), 8);
    (root, manifest)
}
fn fixture_hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect()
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
        raw_rows(&decoded, index),
        fixture_hex(case["expectedEffectiveHex"].as_str().unwrap())
    );
}
fn render(
    renderer: &mut OffscreenRenderer,
    rig: mesh2motion_rust_fork_desktop_wgpu_renderer::AnimatedMorphRig,
    times: &[f64],
) -> Vec<Frame> {
    let pose = rig.pose_at(0.).unwrap();
    assert_ne!(pose, rig.pose_at(rig.duration() / 2.).unwrap());
    renderer.load_animated_morph_rig(rig).unwrap();
    assert!(
        renderer.set_pose(pose).is_err(),
        "source-owned dynamic morph timeline must reject separate pose"
    );
    let mut frames = Vec::new();
    for &time in times {
        renderer.set_morph_time(time).unwrap();
        let frame = renderer.render_frame().unwrap();
        assert_eq!(frame.rgba.len(), 256 * 256 * 4);
        assert!(
            frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 0)
                .count()
                > 100,
            "empty Vulkan frame"
        );
        frames.push(frame);
    }
    assert_ne!(
        frames[0].rgba, frames[1].rgba,
        "actual source animation must alter pixels"
    );
    assert_eq!(frames[1].rgba, frames[3].rgba, "repeat midpoint seek drift");
    frames
}
#[test]
#[ignore = "guarded actual renderer-only Vulkan combined sparse meshopt source animation"]
fn actual_combined_sparse_meshopt_renderer_only_vulkan() {
    let (root, manifest) = fixture();
    let mut renderer = OffscreenRenderer::new(RendererConfig {
        width: 256,
        height: 256,
        max_frames: 1,
    })
    .unwrap();
    assert_eq!(renderer.backend(), BackendKind::Vulkan);
    let mut passed = 0;
    for case in manifest["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c.get("invalid").is_none())
    {
        let files = [&case["dense"], &case["compressed"]];
        let paths = files.map(|f| root.join(f["name"].as_str().unwrap()));
        let bytes = paths.each_ref().map(|p| std::fs::read(p).unwrap());
        for (i, b) in bytes.iter().enumerate() {
            assert_eq!(sha_file(&paths[i]), files[i]["sha256"].as_str().unwrap());
            verify_effective(b, case);
        }
        verify_pair(&bytes[0], &bytes[1]);
        let dense = SkinnedRig::load_animated_morph_bytes(&bytes[0]).unwrap();
        let compressed = SkinnedRig::load_animated_morph_bytes(&bytes[1]).unwrap();
        assert_eq!(dense.duration(), compressed.duration());
        compare_rig(dense.rig(), compressed.rig());
        let midpoint = dense.duration() / 2.;
        let times = [0., midpoint, dense.duration(), midpoint];
        for &t in &times {
            assert_eq!(dense.pose_at(t).unwrap(), compressed.pose_at(t).unwrap());
        }
        // Reuse a single device/renderer and release the preceding actual rig when
        // loading the next one; no overlapping GPU renderer instances.
        let a = render(&mut renderer, dense, &times);
        let b = render(&mut renderer, compressed, &times);
        for (i, (a, b)) in a.iter().zip(&b).enumerate() {
            assert_eq!(
                a.rgba, b.rgba,
                "{} time {} exact Vulkan readback mismatch",
                case["case"], times[i]
            );
        }
        println!("{}: 4 exact Vulkan RGBA readbacks incl endpoint and repeat seek; source-owned morph+skeletal pose identical",case["case"]);
        passed += 1;
    }
    assert_eq!(passed, 5);
}
#[test]
#[ignore = "external pinned combined sparse meshopt invalid decoded-content renderer witness"]
fn actual_combined_sparse_meshopt_renderer_only_refusals() {
    let (root, manifest) = fixture();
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
        assert_eq!(sha_file(&path), f["sha256"].as_str().unwrap());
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
        let err = SkinnedRig::load_animated_morph_bytes(&bytes).unwrap_err();
        assert!(err.to_string().contains(detail));
        passed += 1;
    }
    assert_eq!(passed, 3);
}
