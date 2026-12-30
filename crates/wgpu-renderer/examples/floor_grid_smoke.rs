//! Render the bundled rigs over the native perspective floor/grid and confirm
//! that the shared rig shadow map visibly modulates the floor for Human.

use std::path::Path;

use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    FloorGridSettings, Mat4, NativeRenderer, RendererConfig, SkinnedRig, DARK_FLOOR_RGB,
    DARK_GRID_RGB,
};

const RIGS: [(&str, &str, &str); 9] = [
    ("human", "human", "angry"),
    ("fox", "fox", "bark"),
    ("bird", "bird", "hop"),
    ("dragon", "dragon", "attack"),
    ("kaiju", "kaiju", "attack"),
    ("spider", "spider", "attack"),
    ("snake", "snake", "bite"),
    ("fish", "shark", "bite"),
    ("horse", "horse", "death"),
];

fn explore_camera() -> [f32; 16] {
    let view = Mat4::look_at([0.0, 1.7, 15.0], [0.0, 0.9, 0.0], [0.0, 1.0, 0.0])
        .expect("non-degenerate Explore camera");
    let projection = Mat4::perspective(15.0_f32.to_radians(), 1.0, 0.1, 10_000.0)
        .expect("valid Explore perspective");
    projection.multiply(view).to_array()
}

fn projected_y(view_proj: &[f32; 16], point: [f32; 3]) -> f32 {
    let [x, y, z] = point;
    let clip_y = view_proj[1] * x + view_proj[5] * y + view_proj[9] * z + view_proj[13];
    let clip_w = view_proj[3] * x + view_proj[7] * y + view_proj[11] * z + view_proj[15];
    clip_y / clip_w
}

fn pose_bounds(rig: &SkinnedRig, pose: &[[f32; 16]]) -> ([f32; 3], [f32; 3]) {
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    for vertex in &rig.vertices {
        let mut world = [0.0; 3];
        for influence in 0..4 {
            let weight = vertex.weights[influence];
            let joint = usize::from(vertex.joints[influence]);
            let matrix = pose[joint];
            let [x, y, z] = vertex.position;
            let transformed = [
                matrix[0] * x + matrix[4] * y + matrix[8] * z + matrix[12],
                matrix[1] * x + matrix[5] * y + matrix[9] * z + matrix[13],
                matrix[2] * x + matrix[6] * y + matrix[10] * z + matrix[14],
            ];
            for axis in 0..3 {
                world[axis] += transformed[axis] * weight;
            }
        }
        for axis in 0..3 {
            minimum[axis] = minimum[axis].min(world[axis]);
            maximum[axis] = maximum[axis].max(world[axis]);
        }
    }
    (minimum, maximum)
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
    let evidence = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../coordination/reports/M2M-034");
    std::fs::create_dir_all(&evidence).expect("create floor evidence directory");
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 256,
        height: 256,
        max_frames: 1,
    })
    .expect("valid frame configuration");
    renderer
        .set_floor_grid(FloorGridSettings {
            floor_rgb: DARK_FLOOR_RGB,
            grid_rgb: DARK_GRID_RGB,
            visible: true,
        })
        .expect("valid dark floor settings");

    for (rig_id, asset_id, clip_id) in RIGS {
        let model = assets.join(asset_id).join("model.glb");
        let clip = assets
            .join(asset_id)
            .join("animations")
            .join(format!("{clip_id}.glb"));
        let rig = SkinnedRig::load(&model, Some(&clip))
            .unwrap_or_else(|error| panic!("failed to load {rig_id}: {error}"));
        let pose = rig.skin_matrices(if rig_id == "human" {
            0.0
        } else {
            rig.duration() * 0.35
        });
        let view_proj = explore_camera();
        if rig_id == "human" {
            let (minimum, maximum) = pose_bounds(&rig, &pose);
            println!(
                "animated Human pose y bounds={:?}..{:?}",
                minimum[1], maximum[1]
            );
        }
        renderer
            .load_rig(rig)
            .unwrap_or_else(|error| panic!("failed to create {rig_id}: {error}"));
        renderer.set_view_proj(view_proj);
        renderer.set_pose(pose).expect("set finite pose");
        renderer
            .set_floor_grid(FloorGridSettings {
                floor_rgb: DARK_FLOOR_RGB,
                grid_rgb: DARK_GRID_RGB,
                visible: true,
            })
            .expect("enable floor grid");
        let with_floor = renderer
            .capture_frame()
            .unwrap_or_else(|error| panic!("render {rig_id}: {error}"));
        renderer
            .set_floor_grid(FloorGridSettings {
                floor_rgb: DARK_FLOOR_RGB,
                grid_rgb: DARK_GRID_RGB,
                visible: false,
            })
            .expect("disable floor grid");
        let without_floor = renderer
            .capture_frame()
            .unwrap_or_else(|error| panic!("render {rig_id} without floor: {error}"));
        let delta = differing_pixels(&with_floor.rgba, &without_floor.rgba);
        assert!(
            delta > 0,
            "{rig_id} floor/grid produced no pixel difference"
        );
        let rgba_pixels = with_floor.rgba.as_chunks::<4>().0;
        let floor_or_rig_pixels = rgba_pixels.iter().filter(|pixel| pixel[3] > 0).count();
        assert!(
            floor_or_rig_pixels > 0,
            "{rig_id} rendered no opaque/alpha floor or rig pixels"
        );

        if rig_id == "human" {
            save_png(
                &evidence.join("native-wgpu-floor-grid-human-animated.png"),
                256,
                256,
                &with_floor.rgba,
            );
            println!("animated Human floor_grid_pixel_delta={delta}");
        } else {
            save_png(
                &evidence.join(format!("native-wgpu-floor-grid-{rig_id}.png")),
                256,
                256,
                &with_floor.rgba,
            );
            println!("rig={rig_id} floor_grid_pixel_delta={delta}");
        }
    }

    let human_model = assets.join("human/model.glb");
    let human = SkinnedRig::load(&human_model, None).expect("load static Human bind pose");
    let pose = human.skin_matrices(0.0);
    let (minimum, maximum) = pose_bounds(&human, &pose);
    let model_center = std::array::from_fn(|axis| (minimum[axis] + maximum[axis]) * 0.5);
    let view_proj = explore_camera();
    let floor_ndc_y = projected_y(&view_proj, [0.0, -0.01, 0.0]);
    let model_ndc_y = projected_y(&view_proj, model_center);
    assert!(
        floor_ndc_y < model_ndc_y,
        "Explore floor should project below static Human: floor={floor_ndc_y}, model={model_ndc_y}, bounds={minimum:?}..{maximum:?}"
    );
    renderer.load_rig(human).expect("load static Human on GPU");
    renderer.set_view_proj(view_proj);
    renderer.set_pose(pose).expect("set static Human pose");
    renderer
        .set_floor_grid(FloorGridSettings {
            floor_rgb: DARK_FLOOR_RGB,
            grid_rgb: DARK_GRID_RGB,
            visible: true,
        })
        .unwrap();
    renderer.set_shadow_strength(1.0).unwrap();
    let shadowed = renderer.capture_frame().expect("capture floor with shadow");
    renderer
        .set_floor_grid(FloorGridSettings {
            visible: false,
            ..FloorGridSettings::default()
        })
        .unwrap();
    let model_only = renderer
        .capture_frame()
        .expect("capture Human without floor");
    renderer
        .set_floor_grid(FloorGridSettings {
            visible: true,
            ..FloorGridSettings::default()
        })
        .unwrap();
    renderer.set_shadow_strength(0.0).unwrap();
    let unshadowed = renderer
        .capture_frame()
        .expect("capture floor without shadow");
    let shadow_only_floor_pixels = shadowed
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(unshadowed.rgba.as_chunks::<4>().0)
        .zip(model_only.rgba.as_chunks::<4>().0)
        .filter(|((shadow_pixel, unshadow_pixel), model_pixel)| {
            shadow_pixel[3] > 0 && model_pixel[3] == 0 && shadow_pixel != unshadow_pixel
        })
        .count();
    assert!(
        shadow_only_floor_pixels > 0,
        "Human shadow map did not change floor-only pixels"
    );
    save_png(
        &evidence.join("native-wgpu-floor-grid-human.png"),
        256,
        256,
        &shadowed.rgba,
    );
    save_png(
        &evidence.join("native-wgpu-floor-grid-human-shadow-off.png"),
        256,
        256,
        &unshadowed.rgba,
    );
    println!("static Human bounds={minimum:?}..{maximum:?} floor_grid_shadow_pixels={shadow_only_floor_pixels}");
}
