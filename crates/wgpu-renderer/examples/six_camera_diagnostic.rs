//! Private candidate offscreen renderer's six-camera qualification.
//! Uses the exact independent Three fixture and native CPU geometry module.
//! Captures both projection modes, no live app, no visibility/occlusion claim.
use m2m_observation_geometry::{
    compute_framing, create_observation_camera, CameraMetadata, Framing, ProjectedJoint,
    Projection, RigFrame, Vec3, View,
};
use m2m_scene::RootSetId;
use m2m_scene_render_plan::{
    legacy_preview::{prepare, PreviewLimits, PreviewMode},
    plan, Capabilities, Limits,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    BackendKind, FloorGridSettings, Frame, NativeRenderer, RendererConfig,
};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path, process::Command, sync::Arc};

#[derive(Deserialize)]
struct Oracle {
    camera_geometry_sha256: String,
    reference_factory_sha256: String,
    three_revision: String,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    width: u32,
    height: u32,
    focus: Option<Vec<usize>>,
    provenance: Option<Provenance>,
    positions: Vec<Vec3>,
    frame: RigFrame,
    framing: Framing,
    camera_cases: Vec<CameraCase>,
}
#[derive(Deserialize, serde::Serialize)]
struct Provenance {
    model: String,
    model_sha256: String,
    rig: String,
    rig_sha256: String,
    live_fingerprint: String,
    joints: usize,
}
#[derive(Deserialize)]
struct CameraCase {
    view: View,
    projection: Projection,
    metadata: CameraMetadata,
    joints: Vec<ProjectedJoint>,
}
fn digest(p: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(p)
        .output()
        .expect("sha256sum");
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .into()
}
fn close(a: f64, b: f64, max: &mut f64, ctx: &str) {
    let delta = (a - b).abs();
    *max = (*max).max(delta);
    assert!(
        delta <= 2e-10 * (1. + a.abs().max(b.abs())),
        "{ctx}: {a} != {b}, delta {delta}"
    );
}
fn compare(a: &[f64], b: &[f64], max: &mut f64, ctx: &str) {
    assert_eq!(a.len(), b.len());
    for (&x, &y) in a.iter().zip(b) {
        close(x, y, max, ctx);
    }
}
fn matrix_product(a: [f64; 16], b: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        let row = i % 4;
        let c = i / 4;
        (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum()
    })
}
fn transform(a: [f64; 16], b: [f64; 4]) -> [f64; 4] {
    std::array::from_fn(|r| a[r] * b[0] + a[4 + r] * b[1] + a[8 + r] * b[2] + a[12 + r] * b[3])
}
/// Exact convention boundary: source metadata uses Three/WebGL NDC z -1..1,
/// WGPU depth clipping is 0..1. x, y and w unchanged.
fn webgpu_matrix(m: &CameraMetadata) -> ([f64; 16], [f32; 16]) {
    let mut mat = matrix_product(m.projection_matrix, m.view_matrix);
    for c in 0..4 {
        mat[c * 4 + 2] = 0.5 * mat[c * 4 + 2] + 0.5 * mat[c * 4 + 3];
    }
    let packed = mat.map(|v| v as f32);
    assert!(packed.iter().all(|v| v.is_finite()));
    (mat, packed)
}
fn camera_metadata(a: &CameraMetadata, b: &CameraMetadata, max: &mut f64, ctx: &str) {
    assert_eq!(a.projection, b.projection);
    compare(&a.position, &b.position, max, ctx);
    compare(&a.target, &b.target, max, ctx);
    compare(&a.up, &b.up, max, ctx);
    close(a.near, b.near, max, ctx);
    close(a.far, b.far, max, ctx);
    compare(&a.view_matrix, &b.view_matrix, max, ctx);
    compare(&a.projection_matrix, &b.projection_matrix, max, ctx);
    for (x, y) in [
        (a.left, b.left),
        (a.right, b.right),
        (a.top, b.top),
        (a.bottom, b.bottom),
        (a.fov_degrees, b.fov_degrees),
        (a.aspect, b.aspect),
    ] {
        match (x, y) {
            (Some(x), Some(y)) => close(x, y, max, ctx),
            (None, None) => {}
            _ => panic!("{ctx} metadata field presence"),
        }
    }
}
fn view_name(view: View) -> &'static str {
    match view {
        View::Front => "front",
        View::Back => "back",
        View::Left => "left",
        View::Right => "right",
        View::Top => "top",
        View::Bottom => "bottom",
    }
}
fn projection_name(proj: Projection) -> &'static str {
    match proj {
        Projection::Orthographic => "orthographic",
        Projection::Perspective => "perspective",
    }
}
fn save(path: &Path, frame: &Frame) {
    let mut enc = png::Encoder::new(
        std::fs::File::create(path).unwrap(),
        frame.info.width,
        frame.info.height,
    );
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&frame.rgba)
        .unwrap();
}
fn frame_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}
fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let reports = root.join("coordination/reports").canonicalize().unwrap();
    let out = std::env::var_os("M2M_SIX_CAMERA_OUTPUT")
        .map(|p| Path::new(&p).canonicalize().unwrap())
        .expect("fresh private output");
    assert!(out.starts_with(&reports) && out != reports && out.is_dir());
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    let oracle: Oracle = serde_json::from_str(include_str!(
        "../../m2m-observation-geometry/tests/fixtures/three-geometry.json"
    ))
    .unwrap();
    assert_eq!(oracle.cases.len(), 11);
    assert_eq!(oracle.three_revision, "187");
    let pinned =
        include_str!("../../m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv");
    let mut max_position = 0.0f64;
    let mut max_matrix = 0.0f64;
    let mut max_projection = 0.0f64;
    let mut pairs = 0;
    let mut different = 0usize;
    let mut max_pixel = 0u8;
    let mut distinct_fail = 0;
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 800,
        height: 400,
        max_frames: 1,
    })
    .unwrap();
    renderer
        .set_floor_grid(FloorGridSettings {
            visible: false,
            ..Default::default()
        })
        .unwrap();
    renderer.set_skeleton_visible(false);
    // Mesh-only image; incompatible floor/overlay should not count as a
    // nonblank character capture. Shadow strength retained at default.
    for case in oracle.cases.iter().take(9) {
        let provenance = case.provenance.as_ref().unwrap();
        assert_eq!((case.width, case.height), (800, 400));
        assert!(case.focus.is_none());
        let model = root.join("native-assets").join(&provenance.model);
        let template = root.join("native-assets").join(&provenance.rig);
        assert_eq!(digest(&model), provenance.model_sha256);
        assert_eq!(digest(&template), provenance.rig_sha256);
        let row: Vec<_> = pinned
            .lines()
            .find(|line| line.starts_with(&provenance.model_sha256))
            .expect("exact same prepared GPU reference")
            .split('\t')
            .collect();
        assert_eq!(
            row[6],
            format!("mesh2motion-app/static/{}", provenance.model)
        );
        let source = Arc::new(
            m2m_glb_scene::decode(
                &std::fs::read(&model).unwrap(),
                &m2m_glb_scene::ImportLimits::default(),
            )
            .unwrap(),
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
        let worlds = (0..source.scene().nodes.len())
            .map(|i| source.world(m2m_scene::NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        let positions = prepared
            .joints()
            .iter()
            .map(|j| {
                let w = worlds[j.node.index()];
                [w.0[9], w.0[10], w.0[11]]
            })
            .collect::<Vec<_>>();
        let identity=prepared.joints().iter().map(|j|serde_json::json!({"node_id":j.node.index(),"source_id":j.source_id,"name":j.name,"inverse_bind":j.inverse_bind.0})).collect::<Vec<_>>();
        assert_eq!(positions.len(), provenance.joints);
        assert_eq!(positions.len(), case.positions.len());
        let mut rig_max = 0.;
        for (&a, &b) in positions.iter().zip(&case.positions) {
            compare(&a, &b, &mut rig_max, &case.name);
        }
        max_position = max_position.max(rig_max);
        let framing =
            compute_framing(&positions, case.frame, case.width, case.height, None).unwrap();
        compare(
            &framing.center,
            &case.framing.center,
            &mut max_matrix,
            &case.name,
        );
        compare(
            &framing.bounds.min,
            &case.framing.bounds.min,
            &mut max_matrix,
            &case.name,
        );
        compare(
            &framing.bounds.max,
            &case.framing.bounds.max,
            &mut max_matrix,
            &case.name,
        );
        for (a, b) in [
            framing.half_width,
            framing.half_height,
            framing.depth_extent,
            framing.diagonal,
            framing.margin,
        ]
        .into_iter()
        .zip([
            case.framing.half_width,
            case.framing.half_height,
            case.framing.depth_extent,
            case.framing.diagonal,
            case.framing.margin,
        ]) {
            close(a, b, &mut max_matrix, &case.name);
        }
        let pose = prepared.prepare_pose(&worlds).unwrap();
        let palette = pose.matrices().to_vec();
        let unshaded = format!("{:?}", prepared.unshaded());
        renderer.load_scene_diagnostic(prepared, pose).unwrap();
        assert_eq!(renderer.backend(), Some(BackendKind::Vulkan));
        let mut entries = vec![];
        let mut ortho = BTreeSet::new();
        let mut perspective = BTreeSet::new();
        assert_eq!(case.camera_cases.len(), 12);
        for expected in &case.camera_cases {
            let tag = format!(
                "{}-{}-{}",
                case.name,
                projection_name(expected.projection),
                view_name(expected.view)
            );
            let camera = create_observation_camera(
                expected.view,
                framing,
                case.width,
                case.height,
                expected.projection,
            )
            .unwrap();
            let m = camera.metadata();
            camera_metadata(m, &expected.metadata, &mut max_matrix, &tag);
            let (gpu64, gpu32) = webgpu_matrix(m);
            let (three64, three32) = webgpu_matrix(&expected.metadata);
            compare(&gpu64, &three64, &mut max_matrix, &tag);
            let mut in_frame = 0;
            assert_eq!(expected.joints.len(), positions.len());
            for (&p, e) in positions.iter().zip(&expected.joints) {
                let a = camera.project_joint(p).unwrap();
                compare(
                    &[a.u, a.v, a.depth],
                    &[e.u, e.v, e.depth],
                    &mut max_projection,
                    &tag,
                );
                assert_eq!(a.in_frame, e.in_frame);
                let world = [p[0], p[1], p[2], 1.];
                let clip = transform(gpu64, world);
                let u = (clip[0] / clip[3] + 1.) * 0.5;
                let v = (1. - clip[1] / clip[3]) * 0.5;
                compare(&[u, v], &[a.u, a.v], &mut max_projection, &tag);
                let z = clip[2] / clip[3];
                if a.in_frame {
                    assert!((-1e-10..=1. + 1e-10).contains(&z));
                    in_frame += 1;
                }
            }
            renderer.set_view_proj(gpu32);
            let native = renderer.capture_frame().unwrap();
            renderer.set_view_proj(three32);
            let reference = renderer.capture_frame().unwrap();
            let foreground = native
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] != 0)
                .count();
            let transparent = native
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] == 0)
                .count();
            assert!(
                foreground > 0 && transparent > 0,
                "{tag} not mesh-only nonblank output"
            );
            let hash = frame_hash(&native.rgba);
            let ref_hash = frame_hash(&reference.rgba);
            let diff = native
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(reference.rgba.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            let delta = native
                .rgba
                .iter()
                .zip(&reference.rgba)
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap_or(0);
            let packed_exact = gpu32.map(f32::to_bits) == three32.map(f32::to_bits);
            if packed_exact {
                assert_eq!(
                    diff, 0,
                    "same packed camera and pose must produce identical capture"
                );
            }
            different += diff;
            max_pixel = max_pixel.max(delta);
            pairs += 1;
            match expected.projection {
                Projection::Orthographic => {
                    ortho.insert(hash);
                }
                Projection::Perspective => {
                    perspective.insert(hash);
                }
            }
            save(&out.join(format!("{tag}-native.png")), &native);
            save(&out.join(format!("{tag}-three-matrix.png")), &reference);
            println!("CAM {tag}: foreground={foreground} transparent={transparent} in_frame_joints={in_frame} native={hash:016x} reference={ref_hash:016x} packed_exact={packed_exact} differing_pixels={diff} max_channel_delta={delta}");
            entries.push(serde_json::json!({"view":expected.view,"projection":expected.projection,"native":m,"three":expected.metadata,"native_webgpu_f64":gpu64,"three_webgpu_f64":three64,"native_webgpu_f32":gpu32,"three_webgpu_f32":three32,"packed_exact":packed_exact,"foreground":foreground,"transparent":transparent,"geometric_in_frame_joints":in_frame,"differing_pixels":diff,"max_channel_delta":delta,"native_rgba_fnv":format!("{hash:016x}"),"reference_rgba_fnv":format!("{ref_hash:016x}")}));
        }
        let distinct = (ortho.len(), perspective.len());
        if distinct != (6, 6) {
            distinct_fail += 1;
        }
        println!("RIG {} ordered rest world pose max delta {rig_max:.12e}, distinct views ortho/persp {distinct:?}",case.name);
        let metadata = serde_json::json!({"case":case.name,"provenance":provenance,"camera_geometry_sha256":oracle.camera_geometry_sha256,"reference_factory_sha256":oracle.reference_factory_sha256,"three_revision":oracle.three_revision,"source_identity":identity,"positions":positions,"source_pose_palette":palette,"framing":framing,"unshaded":unshaded,"size":[case.width,case.height],"floor_grid":false,"skeleton_overlay":false,"distinct_views":distinct,"cameras":entries});
        std::fs::write(
            out.join(format!("{}-metadata.json", case.name)),
            serde_json::to_string_pretty(&metadata).unwrap(),
        )
        .unwrap();
    }
    println!("CAMERA_RESULT pairs={pairs} max_joint_position_delta={max_position:.12e} max_camera_metadata_delta={max_matrix:.12e} max_projection_delta={max_projection:.12e} different_pixels={different} max_channel_delta={max_pixel} rigs_failed_distinct={distinct_fail}");
    assert_eq!(pairs, 108);
    assert_eq!(distinct_fail, 0);
    // Independent Three CPU fixture and WGPU conversion should provide
    // identical captures for equivalent source pose and camera.
    assert_eq!(
        different, 0,
        "record real differences if numerical matrix rounding affects images"
    );
}
