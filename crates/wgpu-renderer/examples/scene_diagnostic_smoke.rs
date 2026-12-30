//! Feature-only isolated source-vs-legacy private Vulkan diagnostic.
//! No application, host or real user session interaction.
#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use m2m_scene::{NodeId, RootSetId};
use m2m_scene_render_plan::{
    legacy_preview::{prepare, PreviewLimits, PreviewMode, ReferenceJoint},
    plan, Capabilities, Limits,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    BackendKind, Frame, Mat4, MaterialTexture, NativeRenderer, RendererConfig, SkinnedRig,
};
use std::{path::Path, process::Command, sync::Arc};
fn transformed_position(matrix: &[f32; 16], position: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = position;
    [
        matrix[0] * x + matrix[4] * y + matrix[8] * z + matrix[12],
        matrix[1] * x + matrix[5] * y + matrix[9] * z + matrix[13],
        matrix[2] * x + matrix[6] * y + matrix[10] * z + matrix[14],
    ]
}

fn fit_camera(rig: &SkinnedRig, poses: &[&[[f32; 16]]], angled: bool) -> [f32; 16] {
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    for pose in poses {
        for vertex in &rig.vertices {
            let mut position = [0.0; 3];
            let mut total_weight = 0.0;
            for influence in 0..4 {
                let weight = vertex.weights[influence];
                if weight <= 0.0 {
                    continue;
                }
                let joint = usize::from(vertex.joints[influence]);
                let matrix = pose.get(joint).unwrap_or_else(|| {
                    panic!("joint index {joint} exceeds {} matrices", pose.len())
                });
                let transformed = transformed_position(matrix, vertex.position);
                for axis in 0..3 {
                    position[axis] += transformed[axis] * weight;
                }
                total_weight += weight;
            }
            if total_weight <= f32::EPSILON {
                position = vertex.position;
            }
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(position[axis]);
                maximum[axis] = maximum[axis].max(position[axis]);
            }
        }
    }

    let center = std::array::from_fn(|axis| (minimum[axis] + maximum[axis]) * 0.5);
    let radius = (0..3)
        .map(|axis| (maximum[axis] - minimum[axis]) * 0.5)
        .map(|extent| extent * extent)
        .sum::<f32>()
        .sqrt()
        .max(0.05);
    let distance = radius / (std::f32::consts::FRAC_PI_8).sin() * 1.15;
    let eye = if angled {
        [
            center[0] + distance * 0.55,
            center[1] + distance * 0.25,
            center[2] + distance * 0.8,
        ]
    } else {
        [center[0], center[1], center[2] + distance]
    };
    let view = Mat4::look_at(eye, center, [0.0, 1.0, 0.0]).expect("non-degenerate camera");
    let projection = Mat4::perspective(
        std::f32::consts::FRAC_PI_4,
        1.0,
        (radius * 0.001).max(0.001),
        distance + radius * 4.0,
    )
    .expect("valid camera projection");
    projection.multiply(view).to_array()
}

fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("create smoke image");
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .expect("write smoke image header")
        .write_image_data(rgba)
        .expect("write smoke image pixels");
}

fn differing_pixels(left: &[u8], right: &[u8]) -> usize {
    assert_eq!(left.len() % 4, 0);
    assert_eq!(left.len(), right.len());
    let (left_pixels, _) = left.as_chunks::<4>();
    let (right_pixels, _) = right.as_chunks::<4>();
    left_pixels
        .iter()
        .zip(right_pixels)
        .filter(|(left, right)| left != right)
        .count()
}

fn digest(p: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(p)
        .output()
        .expect("sha256sum test");
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .into()
}
fn frame_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}
fn compare(label: &str, baseline: &Frame, candidate: &Frame, out: &Path) -> usize {
    assert_eq!(
        (baseline.info.width, baseline.info.height),
        (candidate.info.width, candidate.info.height)
    );
    save_png(
        &out.join(format!("{label}-legacy.png")),
        baseline.info.width,
        baseline.info.height,
        &baseline.rgba,
    );
    save_png(
        &out.join(format!("{label}-candidate.png")),
        candidate.info.width,
        candidate.info.height,
        &candidate.rgba,
    );
    let differing = differing_pixels(&baseline.rgba, &candidate.rgba);
    let max = baseline
        .rgba
        .iter()
        .zip(&candidate.rgba)
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    let foreground = baseline
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] != 0)
        .count();
    let transparent = baseline
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 0)
        .count();
    assert!(foreground > 0 && transparent > 0);
    println!("COMPARE {label} legacy={:016x} candidate={:016x} differing_pixels={differing} max_channel_delta={max} foreground={foreground} transparent={transparent}",frame_hash(&baseline.rgba),frame_hash(&candidate.rgba));
    differing
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let reports = root
        .join("coordination/reports")
        .canonicalize()
        .expect("isolated QA reports");
    let out = std::env::var_os("M2M_SCENE_DIAGNOSTIC_OUTPUT")
        .map(|p| Path::new(&p).canonicalize().expect("output exists"))
        .expect("explicit fresh diagnostic output required");
    assert!(out.starts_with(&reports) && out != reports && out.is_dir());
    assert_eq!(
        std::fs::read_dir(&out).unwrap().count(),
        0,
        "fresh evidence directory"
    );
    let manifest =
        include_str!("../../m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv");
    let legacy_manifest = include_str!("../tests/fixtures/corrected-rig-projection.tsv");
    assert_eq!(manifest.lines().count(), 9);
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 256,
        height: 256,
        max_frames: 1,
    })
    .unwrap();
    let mut total = 0;
    let mut failures = 0;
    for (line, legacy_line) in manifest.lines().zip(legacy_manifest.lines()) {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f[2..].join("\t"), legacy_line);
        let model = native_asset_path::resolve(&root, f[6]);
        let clip = native_asset_path::resolve(&root, f[7]);
        let name = model
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(digest(&model), f[0]);
        assert_eq!(digest(&clip), f[1]);
        let old = SkinnedRig::load(&model, Some(&clip)).expect("independent legacy reference");
        let bytes = std::fs::read(&model).unwrap();
        let source = Arc::new(
            m2m_glb_scene::decode(&bytes, &m2m_glb_scene::ImportLimits::default()).unwrap(),
        );
        let plan = plan(
            &source,
            source.scene().default_root_set.unwrap_or(RootSetId::new(0)),
            &Capabilities::default(),
            &Limits::default(),
        )
        .unwrap();
        let prepared = prepare(
            source.clone(),
            &plan,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default(),
        )
        .unwrap();
        assert_eq!(
            (
                prepared.vertices().len(),
                prepared.indices().len(),
                prepared.joints().len(),
                prepared.primitive_count()
            ),
            (
                old.vertices.len(),
                old.indices.len(),
                old.joint_count(),
                old.primitive_count
            )
        );
        assert_eq!(prepared.indices(), old.indices);
        for (src, legacy) in prepared.vertices().iter().zip(&old.vertices) {
            assert_eq!(
                src.position.map(f32::to_bits),
                legacy.position.map(f32::to_bits)
            );
            assert_eq!(
                src.normal.map(f32::to_bits),
                legacy.normal.map(f32::to_bits)
            );
            assert_eq!(src.uv.map(f32::to_bits), legacy.tex_coord.map(f32::to_bits));
            assert_eq!(src.color.map(f32::to_bits), legacy.color.map(f32::to_bits));
            let nonzero = |j: [u16; 4], w: [f32; 4]| {
                j.into_iter()
                    .zip(w)
                    .filter(|(_, w)| *w != 0.)
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                nonzero(src.joints, src.weights),
                nonzero(legacy.joints, legacy.weights)
            );
        }
        let material = prepared.material();
        let old_texture = old.material.base_color_texture.as_ref().unwrap();
        assert_eq!(material.rgba(), old_texture.rgba);
        assert_eq!(material.dimensions, [old_texture.width, old_texture.height]);
        assert_eq!(material.double_sided, old.material.double_sided);
        assert_eq!(
            material.base_color_factor.map(f32::to_bits),
            old.material.base_color_factor.map(f32::to_bits)
        );
        let candidate_texture = MaterialTexture {
            sampler: Default::default(),
            width: material.dimensions[0],
            height: material.dimensions[1],
            rgba: material.rgba().to_vec(),
        };
        assert_eq!(candidate_texture.mip_chain(), old_texture.mip_chain());
        let reference_ids: Vec<_> = old.joint_nodes.iter().map(|n| n.to_string()).collect();
        let witnesses: Vec<_> = old
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| ReferenceJoint {
                node: NodeId::new(n as u32),
                source_id: &reference_ids[i],
                name: &old.joint_names[i],
                inverse_bind: old.inverse_bind[i].to_array(),
            })
            .collect();
        let t1 = old.duration() * 0.15;
        let t2 = old.duration() * 0.85;
        let p1 = old.skin_matrices(t1);
        let p2 = old.skin_matrices(t2);
        let camera = fit_camera(&old, &[&p1, &p2], true);
        let c1 = prepared
            .prepare_reference_palette(&source, &witnesses, &p1)
            .unwrap();
        let c2 = prepared
            .prepare_reference_palette(&source, &witnesses, &p2)
            .unwrap();
        let mut explicit_pose = None;
        let mut stale_pose = None;
        let mut invalid_initial = None;
        if name == "human" {
            let mut explicit_worlds: Vec<_> = (0..source.scene().nodes.len())
                .map(|i| source.world(NodeId::new(i as u32)).unwrap())
                .collect();
            for (i, joint) in prepared.joints().iter().enumerate() {
                explicit_worlds[joint.node.index()].0[9] += 0.01 * (i as f64).sin();
            }
            explicit_pose = Some(prepared.prepare_pose(&explicit_worlds).unwrap());
            let other = prepare(
                source.clone(),
                &plan,
                PreviewMode::LegacyPreviewCompatibility,
                &PreviewLimits::default(),
            )
            .unwrap();
            stale_pose = Some(other.prepare_pose(&explicit_worlds).unwrap());
            invalid_initial = Some((other, prepared.prepare_pose(&explicit_worlds).unwrap()));
        }
        let explicit_matrices = explicit_pose.as_ref().map(|p| p.matrices().to_vec());
        let record = serde_json::json!({"model":f[6],"clip":f[7],"model_sha256":f[0],"clip_sha256":f[1],"legacy_projection":f[2],"times":[t1,t2],"camera":camera,"palettes":[p1.clone(),p2.clone()],"explicit_source_pose":explicit_matrices,"unshaded":format!("{:?}",prepared.unshaded())});
        std::fs::write(
            out.join(format!("{name}-inputs.json")),
            serde_json::to_string_pretty(&record).unwrap(),
        )
        .unwrap();
        renderer.load_rig(old.clone()).unwrap();
        assert_eq!(renderer.backend(), Some(BackendKind::Vulkan));
        renderer.set_view_proj(camera);
        renderer.set_pose(p1.clone()).unwrap();
        let a1 = renderer.capture_frame().unwrap();
        let repeat = renderer.capture_frame().unwrap();
        assert_eq!(
            a1.rgba, repeat.rgba,
            "legacy baseline nondeterministic {name}"
        );
        renderer.set_pose(p2.clone()).unwrap();
        let a2 = renderer.capture_frame().unwrap();
        assert!(
            differing_pixels(&a1.rgba, &a2.rgba) > 0,
            "legacy pose must visibly move: {name}"
        );
        let mut extras = Vec::new();
        if let Some(exact) = &explicit_matrices {
            renderer.set_pose(exact.clone()).unwrap();
            extras.push(("source-world", renderer.capture_frame().unwrap()));
            renderer.set_wireframe(true);
            extras.push(("wireframe", renderer.capture_frame().unwrap()));
            renderer.set_wireframe(false);
            renderer.set_shadow_strength(0.).unwrap();
            extras.push(("no-shadow", renderer.capture_frame().unwrap()));
            renderer.set_shadow_strength(1.).unwrap();
            renderer.set_light_strength(14.).unwrap();
            extras.push(("light14", renderer.capture_frame().unwrap()));
            renderer.set_light_strength(10.).unwrap();
            for (_, extra) in &extras[1..] {
                assert!(
                    differing_pixels(&extras[0].1.rgba, &extra.rgba) > 0,
                    "diagnostic toggle must visibly differ"
                );
            }
        }
        if let Some((other, wrong_pose)) = invalid_initial {
            assert!(
                renderer.load_scene_diagnostic(other, wrong_pose).is_err(),
                "mismatched initial pose must refuse"
            );
            assert_eq!(
                renderer.capture_frame().unwrap().rgba,
                extras[0].1.rgba,
                "refused candidate load retains prior legacy draw"
            );
            println!("REFUSAL mismatched initial pose preserved legacy frame exactly");
        }
        renderer.load_scene_diagnostic(prepared, c1).unwrap();
        renderer.set_view_proj(camera);
        assert!(
            renderer.set_pose(p1.clone()).is_err(),
            "raw legacy palette must be refused"
        );
        let b1 = renderer.capture_frame().unwrap();
        renderer.set_scene_diagnostic_pose(c2).unwrap();
        let b2 = renderer.capture_frame().unwrap();
        for (tag, a, b) in [("a", &a1, &b1), ("b", &a2, &b2)] {
            total += 1;
            failures += usize::from(compare(&format!("{name}-{tag}"), a, b, &out) > 0);
        }
        if let Some(explicit) = explicit_pose {
            renderer.set_scene_diagnostic_pose(explicit).unwrap();
            let candidate = renderer.capture_frame().unwrap();
            failures +=
                usize::from(compare("human-source-world", &extras[0].1, &candidate, &out) > 0);
            let stale = stale_pose.expect("constructed wrong preparation token");
            assert!(renderer.set_scene_diagnostic_pose(stale).is_err());
            assert_eq!(
                candidate.rgba,
                renderer.capture_frame().unwrap().rgba,
                "refused pose must retain draw"
            );
            println!("REFUSAL stale candidate pose preserved candidate frame exactly");
            renderer.set_wireframe(true);
            let candidate = renderer.capture_frame().unwrap();
            renderer.set_wireframe(false);
            failures += usize::from(compare("human-wireframe", &extras[1].1, &candidate, &out) > 0);
            renderer.set_shadow_strength(0.).unwrap();
            let candidate = renderer.capture_frame().unwrap();
            renderer.set_shadow_strength(1.).unwrap();
            failures += usize::from(compare("human-no-shadow", &extras[2].1, &candidate, &out) > 0);
            renderer.set_light_strength(14.).unwrap();
            let candidate = renderer.capture_frame().unwrap();
            renderer.set_light_strength(10.).unwrap();
            failures += usize::from(compare("human-light14", &extras[3].1, &candidate, &out) > 0);
        }
    }
    println!("PAIRS pinned_comparison={total} extra_human=4 failures={failures}");
    assert_eq!(total, 18);
    assert_eq!(failures, 0, "actual GPU equality failed; preserve evidence");
}
