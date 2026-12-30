//! Standalone actual Vulkan animated source-world fixture parity. Exact typed
//! source-node pose versus independently composed legacy skin palette.
//! Explicit native-source-clock mode evaluates the pinned native model+clip
//! before comparing to the same frozen independent Three world receipt.
//! No Tauri, MCP, mounted Three owner, installed app or normal viewport.
#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use m2m_observation_geometry::{
    compute_framing, create_observation_camera, CameraMetadata, Projection, RigFrame, View,
};
use m2m_scene::Affine64;
use m2m_scene_render_plan::{
    legacy_preview::{prepare, PoseOrigin, PreviewLimits, PreviewMode},
    plan, Capabilities, Limits,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    BackendKind, FloorGridSettings, Frame, NativeRenderer, RendererConfig, SkinnedRig,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

#[path = "../../m2m-glb-scene/tests/support/source_time.rs"]
mod source_time;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 128;
const FIXTURE_SHA: &str = "f56974b943fe7493db327a4d4cdfa380686dd229ae23a2b2caee95017bcaeb3a";
const FIXTURE: &str = include_str!("../tests/fixtures/source-world-animated-poses.json");
const PINS: &str =
    include_str!("../../m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    family: String,
    fraction: f64,
    time: f64,
    request: Request,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: String,
    source_sha256: String,
    source_path: String,
    source_recipe: String,
    owner_epoch: String,
    generation: u64,
    sequence: u64,
    nodes: Vec<Node>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    source_node_id: usize,
    world: [f64; 12],
}

fn digest(path: &Path) -> String {
    let output = Command::new("sha256sum").arg(path).output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .into()
}
fn expanded(a: [f64; 12]) -> [f64; 16] {
    [
        a[0], a[1], a[2], 0., a[3], a[4], a[5], 0., a[6], a[7], a[8], 0., a[9], a[10], a[11], 1.,
    ]
}
// Independent full matrix product on raw legacy skin, no prepared-palette bypass.
fn multiply(a: [f64; 16], b: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        let c = i / 4;
        let r = i % 4;
        a[r] * b[c * 4]
            + a[4 + r] * b[c * 4 + 1]
            + a[8 + r] * b[c * 4 + 2]
            + a[12 + r] * b[c * 4 + 3]
    })
}
fn camera_columns(camera: &CameraMetadata) -> [f32; 16] {
    // Match exact host convention: WebGL clip -1..1 to WGPU 0..1.
    let a = camera.projection_matrix;
    let b = camera.view_matrix;
    let mut m: [f64; 16] = std::array::from_fn(|i| {
        let (c, r) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum()
    });
    for c in 0..4 {
        m[c * 4 + 2] = 0.5 * m[c * 4 + 2] + 0.5 * m[c * 4 + 3];
    }
    let packed = m.map(|v| v as f32);
    assert!(packed.iter().all(|v| v.is_finite()));
    packed
}
fn comparison(left: &[f32], right: &[f32]) -> usize {
    assert_eq!(left.len(), right.len());
    let mut signed_zero = 0;
    for (&a, &b) in left.iter().zip(right) {
        assert!(a.is_finite() && b.is_finite());
        if a.to_bits() != b.to_bits() {
            assert!(a == 0. && b == 0., "nonzero packed mismatch {a} versus {b}");
            signed_zero += 1;
        }
    }
    signed_zero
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
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}
fn save(path: &Path, frame: &Frame) {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&frame.rgba)
        .unwrap();
}
fn verify_frame(frame: &Frame) -> usize {
    assert_eq!((frame.info.width, frame.info.height), (WIDTH, HEIGHT));
    assert_eq!(frame.info.format, "rgba8");
    assert_eq!(frame.info.byte_len, (WIDTH * HEIGHT * 4) as usize);
    assert_eq!(frame.rgba.len(), frame.info.byte_len);
    let foreground = frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] != 0)
        .count();
    assert!(foreground > 0 && foreground < (WIDTH * HEIGHT) as usize);
    foreground
}

fn main() {
    let source_clock = match std::env::var("M2M_D1_STANDALONE_POSE_SOURCE") {
        Err(std::env::VarError::NotPresent) => false, // preserved supplied-world fixture gate
        Ok(mode) if mode == "native-source-clock" => true,
        _ => panic!("unknown explicit private diagnostic pose mode"),
    };
    let Some(revision) = option_env!("M2M_D1_STANDALONE_REVISION") else {
        eprintln!("build with exact detached revision");
        std::process::exit(2);
    };
    let expected = std::env::var("M2M_D1_EXPECTED_REVISION").expect("expected private revision");
    assert_eq!(revision, expected);
    assert_eq!(revision.len(), 40);
    assert!(revision
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    assert!(
        std::env::var_os("DISPLAY").is_none()
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
    );
    let runtime =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("private runtime directory"));
    let private = runtime.parent().unwrap();
    assert_eq!(private.parent(), Some(Path::new("/tmp")));
    assert!(private
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("m2m-d1-standalone."));
    assert_eq!(runtime, private.join("run"));
    assert_eq!(
        std::env::var_os("HOME").map(PathBuf::from),
        Some(private.join("home"))
    );
    assert_eq!(runtime.canonicalize().unwrap(), runtime);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let reports = root.join("coordination/reports").canonicalize().unwrap();
    let out =
        PathBuf::from(std::env::var_os("M2M_D1_STANDALONE_OUTPUT").expect("fresh private output"))
            .canonicalize()
            .unwrap();
    assert!(out.starts_with(&reports) && out != reports);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/source-world-animated-poses.json");
    assert_eq!(digest(&fixture_path), FIXTURE_SHA);
    assert_eq!(fs::read(&fixture_path).unwrap(), FIXTURE.as_bytes());
    assert_eq!(FIXTURE.len(), 279_487);
    let samples: Vec<Sample> = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(samples.len(), 18);
    let explicit = RigFrame {
        up: [0., 1., 0.],
        right: [1., 0., 0.],
        forward: [0., 0., -1.],
    };
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: WIDTH,
        height: HEIGHT,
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
    let mut families = BTreeMap::new();
    let (
        mut node_total,
        mut joint_total,
        mut signed_zero_palette,
        mut signed_zero_ibm,
        mut pairs,
        mut different_pixels,
        mut max_delta,
    ) = (0, 0, 0, 0, 0, 0, 0);
    let mut evidence = vec![];
    let mut max_source_world_delta = 0_f64;
    let mut generated_world_count = 0;
    for (sample_index, sample) in samples.iter().enumerate() {
        let r = &sample.request;
        assert_eq!(r.schema, "m2m-source-world-1");
        assert_eq!(r.source_recipe, "direct-embedded-v1");
        assert_eq!(r.owner_epoch, "a".repeat(64));
        assert_eq!(r.generation, 1);
        assert!(matches!(r.sequence, 2 | 4));
        assert!(sample.time.is_finite() && sample.time > 0.);
        assert!([0.15, 0.85].contains(&sample.fraction));
        *families.entry(&sample.family).or_insert(0) += 1;
        let pinned = PINS
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .find(|f| {
                f.len() == 8
                    && f[0] == r.source_sha256
                    && f[6] == format!("mesh2motion-app/static/{}", r.source_path)
            })
            .expect("pinned sample source");
        let model = native_asset_path::resolve(&root, pinned[6]);
        let clip = native_asset_path::resolve(&root, pinned[7]);
        assert_eq!(digest(&model), r.source_sha256);
        assert_eq!(digest(&clip), pinned[1]);
        let model_bytes = fs::read(&model).unwrap();
        assert!(model_bytes.len() < 32 * 1024 * 1024);
        let source = Arc::new(
            m2m_glb_scene::decode(&model_bytes, &m2m_glb_scene::ImportLimits::default()).unwrap(),
        );
        let draw = plan(
            &source,
            source.scene().default_root_set.expect("source root"),
            &Capabilities::default(),
            &Limits::default(),
        )
        .unwrap();
        let prepared = prepare(
            source.clone(),
            &draw,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default(),
        )
        .unwrap();
        assert_eq!(r.nodes.len(), source.scene().nodes.len());
        assert!(r
            .nodes
            .iter()
            .enumerate()
            .all(|(i, node)| node.source_node_id == i
                && source.scene().nodes[i].source_id.as_deref() == Some(i.to_string().as_str())));
        let worlds = if source_clock {
            // Derive the candidate from exact source model and detached clip
            // bytes plus explicit source time. This branch does not consume any
            // recorded world values until the independent comparison below.
            let clip_bytes = fs::read(&clip).unwrap();
            assert!(clip_bytes.len() < 32 * 1024 * 1024);
            let limits = m2m_glb_scene::ImportLimits::default();
            let clip_scene = m2m_glb_scene::decode(&clip_bytes, &limits).unwrap();
            source_time::attest(&source, &clip_scene).unwrap();
            let raw = m2m_glb::parse_glb_strict(&model_bytes, &limits.codec).unwrap();
            let authored_rest = raw.json()["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(source_time::source_trs)
                .collect::<Vec<_>>();
            let source_clip = &clip_scene.scene().clips[0];
            assert!((sample.time - source_clip.duration * sample.fraction).abs() <= 1e-14);
            let generated =
                source_time::evaluate(&source, &authored_rest, source_clip, sample.time).unwrap();
            assert_eq!(generated.len(), r.nodes.len());
            let maximum = generated
                .iter()
                .zip(&r.nodes)
                .map(|(native, receipt)| native.max_abs_difference(Affine64(receipt.world)))
                .fold(0., f64::max);
            assert!(
                maximum <= 1e-12,
                "native source clock diverges: {}",
                sample.family
            );
            max_source_world_delta = max_source_world_delta.max(maximum);
            generated_world_count += generated.len();
            generated
        } else {
            r.nodes
                .iter()
                .map(|node| Affine64(node.world))
                .collect::<Vec<_>>()
        };
        let pose = prepared.prepare_pose(&worlds).unwrap();
        assert_eq!(pose.origin(), PoseOrigin::SourceNodeWorlds);
        let typed_palette = pose.matrices().to_vec();
        let legacy = SkinnedRig::load(&model, None).unwrap();
        assert_eq!(legacy.nodes.len(), r.nodes.len());
        assert_eq!(legacy.vertices.len(), prepared.vertices().len());
        assert_eq!(legacy.indices.as_slice(), prepared.indices());
        assert_eq!(legacy.joint_count(), prepared.joints().len());
        assert_eq!(legacy.inverse_bind.len(), prepared.joints().len());
        let mut ibm_zero = 0;
        for (i, joint) in prepared.joints().iter().enumerate() {
            assert_eq!(legacy.joint_nodes[i], joint.node.index());
            assert_eq!(legacy.joint_names[i], joint.name);
            assert_eq!(joint.source_id, joint.node.index().to_string());
            ibm_zero += comparison(
                &expanded(joint.inverse_bind.0).map(|x| x as f32),
                &legacy.inverse_bind[i].to_array(),
            );
        }
        let legacy_palette: Vec<[f32; 16]> = legacy
            .joint_nodes
            .iter()
            .zip(&legacy.inverse_bind)
            .map(|(&id, ibm)| {
                multiply(expanded(r.nodes[id].world), ibm.to_array().map(f64::from))
                    .map(|v| v as f32)
            })
            .collect();
        let pose_zero = typed_palette
            .iter()
            .zip(&legacy_palette)
            .map(|(a, b)| comparison(a, b))
            .sum::<usize>();
        signed_zero_palette += pose_zero;
        signed_zero_ibm += ibm_zero;
        let positions = prepared
            .joints()
            .iter()
            .map(|joint| {
                let w = r.nodes[joint.node.index()].world;
                [w[9], w[10], w[11]]
            })
            .collect::<Vec<_>>();
        node_total += r.nodes.len();
        joint_total += positions.len();
        let framing = compute_framing(&positions, explicit, WIDTH, HEIGHT, None).unwrap();
        let mut cameras = vec![];
        for projection in [Projection::Orthographic, Projection::Perspective] {
            for view in View::ALL {
                let camera =
                    create_observation_camera(view, framing, WIDTH, HEIGHT, projection).unwrap();
                let metadata = *camera.metadata();
                let projected = positions
                    .iter()
                    .map(|&position| camera.project_joint(position).unwrap())
                    .collect::<Vec<_>>();
                cameras.push((
                    view,
                    projection,
                    metadata,
                    camera_columns(&metadata),
                    projected,
                ));
            }
        }
        let raw_ibm = legacy
            .inverse_bind
            .iter()
            .map(|matrix| matrix.to_array())
            .collect::<Vec<_>>();
        let joint_ids = legacy.joint_nodes.clone();
        let joint_names = legacy.joint_names.clone();
        let mut captured = Vec::with_capacity(12);
        renderer.load_scene_diagnostic(prepared, pose).unwrap();
        assert_eq!(renderer.backend(), Some(BackendKind::Vulkan));
        for (_, _, _, matrix, _) in &cameras {
            renderer.set_view_proj(*matrix);
            let image = renderer.capture_frame().unwrap();
            verify_frame(&image);
            captured.push(image);
        }
        renderer.load_rig(legacy).unwrap();
        renderer.set_pose(legacy_palette.clone()).unwrap();
        assert_eq!(renderer.backend(), Some(BackendKind::Vulkan));
        let mut distinct = [BTreeSet::new(), BTreeSet::new()];
        let mut view_evidence = vec![];
        for (index, ((view, projection, metadata, matrix, projected), native)) in
            cameras.iter().zip(captured.iter()).enumerate()
        {
            renderer.set_view_proj(*matrix);
            let reference = renderer.capture_frame().unwrap();
            let foreground = verify_frame(native);
            // Preserve evidence of all pixel differences; no image substitution.
            let reference_foreground = verify_frame(&reference);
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
                .unwrap();
            different_pixels += diff;
            max_delta = max_delta.max(delta);
            pairs += 1;
            let image_hash = hash(&native.rgba);
            distinct[index / 6].insert(image_hash);
            let tag = format!(
                "sample-{:02}-{}-{}",
                sample_index + 1,
                projection_name(*projection),
                view_name(*view)
            );
            let native_file = format!("{tag}-typed.png");
            let legacy_file = format!("{tag}-legacy.png");
            save(&out.join(&native_file), native);
            save(&out.join(&legacy_file), &reference);
            println!(
                "D1_PAIR {tag} foreground={foreground} differing_pixels={diff} max_delta={delta}"
            );
            view_evidence.push(serde_json::json!({"view":view,"projection":projection,"camera":metadata,"gpu_columns":matrix,"joints":projected,"typed_png":native_file,"legacy_png":legacy_file,"typed_rgba_fnv":format!("{image_hash:016x}"),"legacy_rgba_fnv":format!("{:016x}",hash(&reference.rgba)),"foreground":foreground,"reference_foreground":reference_foreground,"different_pixels":diff,"max_channel_delta":delta}));
        }
        assert_eq!([distinct[0].len(), distinct[1].len()], [6, 6]);
        let mut sample_evidence = serde_json::json!({"family":sample.family,"fraction":sample.fraction,"time":sample.time,"model":pinned[6],"model_sha256":r.source_sha256,"clip":pinned[7],"clip_sha256":pinned[1],"source_nodes":r.nodes.len(),"joint_nodes":joint_ids,"joint_names":joint_names,"raw_inverse_bind":raw_ibm,"typed_palette":typed_palette,"legacy_palette":legacy_palette,"signed_zero_palette":pose_zero,"signed_zero_ibm":ibm_zero,"views":view_evidence});
        if source_clock {
            sample_evidence["native_generated_worlds"] =
                serde_json::json!(worlds.iter().map(|w| w.0).collect::<Vec<_>>());
            sample_evidence["native_source_world_max_delta"] = serde_json::json!(worlds
                .iter()
                .zip(&r.nodes)
                .map(|(a, b)| a.max_abs_difference(Affine64(b.world)))
                .fold(0., f64::max));
        }
        evidence.push(sample_evidence);
    }
    assert_eq!(families.len(), 9);
    assert!(families.values().all(|count| *count == 2));
    assert_eq!(node_total, 1046);
    assert_eq!(joint_total, 1008);
    assert_eq!(pairs, 216);
    assert_eq!(generated_world_count, if source_clock { 1046 } else { 0 });
    let mut manifest = serde_json::json!({"revision":revision,"fixture_sha256":FIXTURE_SHA,"width":WIDTH,"height":HEIGHT,"explicit_frame":explicit,"source_nodes":node_total,"joint_positions":joint_total,"pairs":pairs,"different_pixels":different_pixels,"max_channel_delta":max_delta,"signed_zero_palette":signed_zero_palette,"signed_zero_ibm":signed_zero_ibm,"samples":evidence,"scope":"standalone-vulkan-fixture-only"});
    if source_clock {
        manifest["scope"] = serde_json::json!("standalone-vulkan-native-source-clock-v1");
        manifest["native_generated_world_count"] = serde_json::json!(generated_world_count);
        manifest["native_source_world_max_delta"] = serde_json::json!(max_source_world_delta);
        println!("D1_NATIVE_SOURCE_CLOCK worlds={generated_world_count} max_world_delta={max_source_world_delta:.12e}");
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out.join("manifest.json"))
        .unwrap();
    file.write_all(&serde_json::to_vec_pretty(&manifest).unwrap())
        .unwrap();
    println!("D1_STANDALONE_RESULT pairs={pairs} different_pixels={different_pixels} max_channel_delta={max_delta} signed_zero_palette={signed_zero_palette} signed_zero_ibm={signed_zero_ibm}");
    assert_eq!(different_pixels, 0);
    assert_eq!(max_delta, 0);
}
