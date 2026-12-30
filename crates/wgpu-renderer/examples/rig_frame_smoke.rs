//! Diagnostic: load and render each bundled rig through the native wgpu path.
//! Run with `cargo run --offline --example rig_frame_smoke` from `crates/wgpu-renderer`.

use std::path::Path;

use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    Mat4, NativeRenderer, RendererConfig, SkinnedRig,
};

const RIGS: [(&str, &str, &str); 9] = [
    ("human", "human", "attack-ground-pound"),
    ("fox", "fox", "bark"),
    ("bird", "bird", "hop"),
    ("dragon", "dragon", "attack"),
    ("kaiju", "kaiju", "attack"),
    ("spider", "spider", "attack"),
    ("snake", "snake", "bite"),
    ("fish", "shark", "bite"),
    ("horse", "horse", "death"),
];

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

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets/assets");
    // Keep previous captures immutable during a new acceptance pass. The
    // optional directory must already exist inside project QA reports.
    let reports = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../coordination/reports")
        .canonicalize()
        .expect("project report directory");
    let alternate = std::env::var_os("M2M_RIG_SMOKE_OUTPUT").map(|path| {
        let output = Path::new(&path)
            .canonicalize()
            .expect("existing QA directory");
        assert!(
            output != reports && output.starts_with(&reports) && output.is_dir(),
            "rig smoke output must be a project-local report directory"
        );
        output
    });
    let evidence = alternate
        .as_ref()
        .cloned()
        .unwrap_or_else(|| reports.join("M2M-034"));
    std::fs::create_dir_all(&evidence).expect("create smoke evidence directory");
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 256,
        height: 256,
        max_frames: 1,
    })
    .expect("valid frame configuration");

    for (rig_id, asset_id, clip_id) in RIGS {
        let model = assets.join(asset_id).join("model.glb");
        let clip = assets
            .join(asset_id)
            .join("animations")
            .join(format!("{clip_id}.glb"));
        let rig = SkinnedRig::load(&model, Some(&clip)).unwrap_or_else(|error| {
            panic!("failed to load {rig_id} at {model:?} + {clip:?}: {error}")
        });
        let duration = rig.duration();
        assert!(
            duration.is_finite() && duration > 0.0,
            "{rig_id} clip has no duration"
        );
        let first_time = duration * 0.15;
        let second_time = duration * 0.85;
        let first_pose = rig.skin_matrices(first_time);
        let second_pose = rig.skin_matrices(second_time);
        for (timestamp, pose) in [(first_time, &first_pose), (second_time, &second_pose)] {
            assert!(
                pose.iter().flatten().all(|value| value.is_finite()),
                "{rig_id} has a non-finite matrix at {timestamp}"
            );
        }
        let moving = first_pose != second_pose;
        // A shared camera fits both motion positions for fresh QA captures.
        // Keep the historical default diagnostic camera unchanged.
        let view_projection = if alternate.is_some() {
            fit_camera(&rig, &[&first_pose, &second_pose], true)
        } else {
            fit_camera(&rig, &[&first_pose], false)
        };
        let joints = rig.joint_count();
        let vertices = rig.vertices.len();
        let primitives = rig.primitive_count;
        if rig_id == "fish" {
            assert_eq!(
                primitives, 2,
                "Fish must include both the Shark body and Shark pieces meshes"
            );
        }
        let texture = rig
            .material
            .base_color_texture
            .as_ref()
            .expect("bundled rig has a base color texture");
        assert_eq!(
            texture.rgba.len(),
            texture.width as usize * texture.height as usize * 4
        );
        let texture_size = (texture.width, texture.height);
        let textured_rig = rig.clone();
        let mut untextured_rig = rig.clone();
        untextured_rig.material.base_color_texture = None;
        renderer
            .load_rig(textured_rig)
            .unwrap_or_else(|error| panic!("failed to create {rig_id} GPU mesh: {error}"));
        renderer.set_view_proj(view_projection);
        renderer
            .set_pose(first_pose.clone())
            .unwrap_or_else(|error| panic!("failed to set {rig_id} first pose: {error}"));
        let first_frame = renderer
            .capture_frame()
            .unwrap_or_else(|error| panic!("failed to render {rig_id} first pose: {error}"));
        renderer
            .set_pose(second_pose)
            .unwrap_or_else(|error| panic!("failed to set {rig_id} second pose: {error}"));
        let second_frame = renderer
            .capture_frame()
            .unwrap_or_else(|error| panic!("failed to render {rig_id} second pose: {error}"));
        if alternate.is_some() {
            for (tag, frame) in [("a", &first_frame), ("b", &second_frame)] {
                save_png(
                    &evidence.join(format!("{rig_id}-{tag}.png")),
                    frame.info.width,
                    frame.info.height,
                    &frame.rgba,
                );
            }
        }
        let animated_pixel_delta = differing_pixels(&first_frame.rgba, &second_frame.rgba);
        if moving {
            assert!(
                animated_pixel_delta > 0,
                "{rig_id} matrices move but rendered frames do not differ"
            );
        }
        let mut shadow_pixel_delta = 0;
        if rig_id == "human" {
            renderer
                .set_shadow_strength(0.0)
                .expect("disable directional shadows");
            renderer
                .set_pose(first_pose.clone())
                .expect("restore first pose for shadow comparison");
            let unshadowed = renderer
                .capture_frame()
                .expect("render without directional shadows");
            shadow_pixel_delta = differing_pixels(&first_frame.rgba, &unshadowed.rgba);
            assert!(
                shadow_pixel_delta > 0,
                "directional shadow pass did not change Human pixels"
            );
            renderer
                .set_shadow_strength(1.0)
                .expect("restore directional shadows");
            std::fs::create_dir_all(&evidence).expect("create shadow evidence directory");
            save_png(
                &evidence.join("native-wgpu-human-shadow-on.png"),
                first_frame.info.width,
                first_frame.info.height,
                &first_frame.rgba,
            );
            save_png(
                &evidence.join("native-wgpu-human-shadow-off.png"),
                unshadowed.info.width,
                unshadowed.info.height,
                &unshadowed.rgba,
            );
        }
        let mut light_pixel_delta = 0;
        if rig_id == "human" {
            renderer
                .set_light_strength(14.0)
                .expect("set alternate light strength");
            renderer
                .set_pose(first_pose.clone())
                .expect("restore first pose");
            let brighter_frame = renderer
                .capture_frame()
                .expect("render alternate light strength");
            light_pixel_delta = differing_pixels(&first_frame.rgba, &brighter_frame.rgba);
            assert!(
                light_pixel_delta > 0,
                "light strength did not change Human pixels"
            );
            std::fs::create_dir_all(&evidence).expect("create light-strength evidence directory");
            save_png(
                &evidence.join("native-wgpu-human-light-strength-14.png"),
                brighter_frame.info.width,
                brighter_frame.info.height,
                &brighter_frame.rgba,
            );
            renderer
                .set_light_strength(
                    mesh2motion_rust_fork_desktop_wgpu_renderer::DEFAULT_LIGHT_STRENGTH,
                )
                .expect("restore default light strength");
        }
        if rig_id == "human" {
            std::fs::create_dir_all(&evidence).expect("create smoke evidence directory");
            save_png(
                &evidence.join("native-wgpu-textured-human-attack-a.png"),
                first_frame.info.width,
                first_frame.info.height,
                &first_frame.rgba,
            );
            save_png(
                &evidence.join("native-wgpu-textured-human-attack-b.png"),
                second_frame.info.width,
                second_frame.info.height,
                &second_frame.rgba,
            );
        }
        if rig_id == "fish" {
            std::fs::create_dir_all(&evidence).expect("create fish evidence directory");
            save_png(
                &evidence.join("native-wgpu-fish-two-meshes.png"),
                first_frame.info.width,
                first_frame.info.height,
                &first_frame.rgba,
            );
        }
        renderer
            .load_rig(untextured_rig)
            .expect("load untextured comparison rig");
        renderer.set_view_proj(view_projection);
        renderer
            .set_pose(rig.skin_matrices(first_time))
            .expect("set comparison pose");
        let untextured_frame = renderer
            .capture_frame()
            .expect("render untextured comparison");
        let material_pixel_delta = differing_pixels(&first_frame.rgba, &untextured_frame.rgba);
        assert!(
            material_pixel_delta > 0,
            "{rig_id} texture does not change rendered pixels"
        );
        renderer.load_rig(rig).expect("restore textured rig");
        let rgba_pixels = first_frame.rgba.as_chunks::<4>().0;
        let foreground_pixels = rgba_pixels.iter().filter(|pixel| pixel[3] > 0).count();
        let transparent_pixels = rgba_pixels.iter().filter(|pixel| pixel[3] == 0).count();
        assert!(
            foreground_pixels > 0,
            "{rig_id} rendered no visible rig pixels"
        );
        assert!(
            transparent_pixels > 0,
            "{rig_id} frame covers its entire viewport instead of preserving the scene below"
        );
        println!(
            "rig={rig_id} clip={clip_id} duration={duration:.3}s moving={moving} animation_pixel_delta={animated_pixel_delta} texture_pixel_delta={material_pixel_delta} light_pixel_delta={light_pixel_delta} shadow_pixel_delta={shadow_pixel_delta} texture={}x{} joints={joints} primitives={primitives} vertices={vertices} frame={}x{} foreground_pixels={foreground_pixels} transparent_pixels={transparent_pixels}",
            texture_size.0, texture_size.1, first_frame.info.width, first_frame.info.height
        );
    }
}
