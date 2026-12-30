//! Actual Vulkan source-material coverage for every bundled mesh and variant.
//! No screenshots are fabricated; write the real native framebuffer.
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    Mat4, NativeRenderer, RendererConfig, SkinnedRig,
};
use std::path::{Path, PathBuf};

fn camera(rig: &SkinnedRig, pose: &[[f32; 16]]) -> [f32; 16] {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &rig.vertices {
        let mut p = [0.; 3];
        let mut sum = 0.;
        for lane in 0..4 {
            let w = v.weights[lane];
            if w > 0. {
                let x =
                    Mat4::from_array(pose[usize::from(v.joints[lane])]).transform_point(v.position);
                for k in 0..3 {
                    p[k] += w * x[k];
                }
                sum += w;
            }
        }
        if sum <= f32::EPSILON {
            p = v.position;
        }
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    let center = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
    let radius = (0..3)
        .map(|k| ((max[k] - min[k]) * 0.5).powi(2))
        .sum::<f32>()
        .sqrt()
        .max(0.05);
    let distance = radius / std::f32::consts::FRAC_PI_8.sin() * 1.15;
    let eye = [
        center[0] + distance * 0.35,
        center[1] + distance * 0.15,
        center[2] + distance,
    ];
    let view = Mat4::look_at(eye, center, [0., 1., 0.]).unwrap();
    Mat4::perspective(
        std::f32::consts::FRAC_PI_4,
        1.,
        radius * 0.001,
        distance + radius * 8.,
    )
    .unwrap()
    .multiply(view)
    .to_array()
}
fn png(path: &Path, width: u32, height: u32, rgba: &[u8]) {
    use std::io::Write;
    let mut f = std::fs::File::create(path.with_extension("pam")).unwrap();
    write!(
        f,
        "P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n"
    )
    .unwrap();
    f.write_all(rgba).unwrap();
}
fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets");
    let output = PathBuf::from(
        std::env::var_os("M2M_VARIANT_SMOKE_OUTPUT").expect("explicit private output directory"),
    )
    .canonicalize()
    .unwrap();
    assert!(
        output.is_dir()
            && output
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("native-materials-")
    );
    let mut r = NativeRenderer::new(RendererConfig {
        width: 512,
        height: 512,
        max_frames: 1,
    })
    .unwrap();
    let mut paths = vec![];
    for family in [
        "human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "shark", "horse",
    ] {
        let dir = assets.join(family);
        paths.push((family, dir.join("model.glb")));
        if let Ok(entries) = std::fs::read_dir(dir.join("variations")) {
            for entry in entries {
                let p = entry.unwrap().path();
                if p.extension().and_then(|v| v.to_str()) == Some("glb") {
                    paths.push((family, p));
                }
            }
        }
    }
    paths.sort_by(|a, b| a.1.cmp(&b.1));
    let mut errors = vec![];
    let mut passed = 0;
    for (family, path) in paths {
        let id = format!("{family}-{}", path.file_stem().unwrap().to_string_lossy());
        let clip = (family == "human").then(|| assets.join("human/animations/bow.glb"));
        let rig = match SkinnedRig::load(&path, clip.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("REFUSED {id}: {e}");
                errors.push(format!("{id}: {e}"));
                continue;
            }
        };
        let parts = rig.material_parts.len().max(1);
        if !rig.material_parts.is_empty() {
            let mut cursor = 0;
            for part in &rig.material_parts {
                assert_eq!(part.indices.start, cursor);
                cursor = part.indices.end;
                assert_eq!((part.indices.end - part.indices.start) % 3, 0);
            }
            assert_eq!(cursor, rig.indices.len());
        }
        let pose = rig.skin_matrices(0.0);
        let view = camera(&rig, &pose);
        r.load_rig(rig).unwrap();
        r.set_view_proj(view);
        r.set_pose(pose).unwrap();
        r.set_shadow_strength(1.).unwrap();
        let frame = r.capture_frame().unwrap();
        let visible = frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count();
        assert!(visible > 100, "empty model {id}");
        png(
            &output.join(format!("{id}.png")),
            frame.info.width,
            frame.info.height,
            &frame.rgba,
        );
        if family == "human" && path.file_stem().unwrap() == "base" {
            r.set_shadow_strength(0.).unwrap();
            let off = r.capture_frame().unwrap();
            png(
                &output.join("human-base-shadow-off.png"),
                off.info.width,
                off.info.height,
                &off.rgba,
            );
            assert!(
                off.rgba != frame.rgba,
                "shadow comparison did not affect real frame"
            );
        }
        println!("PASS {id}: {parts} material draws, {visible} visible pixels");
        passed += 1;
    }
    println!("Passed {passed}; failures {}", errors.len());
    assert!(errors.is_empty(), "{errors:?}");
}
