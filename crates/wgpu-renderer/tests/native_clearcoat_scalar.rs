// Temporary standalone renderer test, requires Linux sha256sum and actual Vulkan.
// No GTK, MCP, catalog, retarget map or source mutation dependency.
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    FloorGridSettings, Mat4, MaterialPart, NativeRenderer, RendererConfig, SkinnedRig,
};
use std::path::PathBuf;
const FACTOR: f64 = 0.14098361134529114;
const ROUGH: f64 = 0.44999998807907104;
const COAT: [f32; 2] = [FACTOR as f32, ROUGH as f32];
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../native-assets")
}
fn sha(bytes: &[u8]) -> String {
    // External Linux sha256sum applies the frozen source gate without adding
    // a renderer dependency; hashing stdin binds exactly the bytes decoded.
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}
fn renderer(size: u32) -> NativeRenderer {
    let mut r = NativeRenderer::new(RendererConfig {
        width: size,
        height: size,
        max_frames: 1,
    })
    .unwrap();
    r.set_floor_grid(FloorGridSettings {
        visible: false,
        ..Default::default()
    })
    .unwrap();
    r.set_shadow_strength(0.).unwrap();
    r
}
type Camera = ([f32; 3], [f32; 3], f32);
const BODY: Camera = ([0.35, 1.45, 3.8], [0., 1., 0.], 0.65);
const HEAD: Camera = ([0.20, 1.63, 2.1], [0., 1.62, 0.], 0.3);
fn render(
    r: &mut NativeRenderer,
    rig: &SkinnedRig,
    time: f32,
    (eye, target, fov): Camera,
) -> Vec<u8> {
    r.load_rig(rig.clone()).unwrap();
    r.set_pose(rig.skin_matrices(time)).unwrap();
    r.set_view_proj(
        Mat4::perspective(fov, 1., 0.01, 100.)
            .unwrap()
            .multiply(Mat4::look_at(eye, target, [0., 1., 0.]).unwrap())
            .to_array(),
    );
    r.set_camera_position(eye).unwrap();
    r.capture_frame().unwrap().rgba
}
fn has_coat(rig: &SkinnedRig) -> bool {
    if rig.material_parts.is_empty() {
        rig.material.pbr.is_some_and(|p| p.clearcoat == COAT)
    } else {
        rig.material_parts
            .iter()
            .any(|p| p.material.pbr.is_some_and(|p| p.clearcoat == COAT))
    }
}
fn neutral(rig: &SkinnedRig, rough: f32) -> SkinnedRig {
    let mut b = rig.clone();
    if let Some(p) = &mut b.material.pbr {
        p.clearcoat = [0., rough];
    }
    for part in &mut b.material_parts {
        if let Some(p) = &mut part.material.pbr {
            p.clearcoat = [0., rough];
        }
    }
    b
}
fn compare(a: &[u8], b: &[u8], mask: Option<&[u8]>, size: usize) -> usize {
    assert_eq!(a.len(), b.len());
    let mut count = 0;
    let mut roi = [size, size, 0, 0];
    for (i, (x, y)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .enumerate()
    {
        assert_eq!(x[3], y[3], "alpha at pixel {i}");
        if x[..3] != y[..3] {
            if let Some(mask) = mask {
                assert!(
                    mask[i * 4 + 3] > 0,
                    "coat pixel outside actual shades silhouette: {i}"
                );
            }
            if x[3] == 255 {
                count += 1;
                roi[0] = roi[0].min(i % size);
                roi[1] = roi[1].min(i / size);
                roi[2] = roi[2].max(i % size);
                roi[3] = roi[3].max(i / size);
            }
        }
    }
    println!(
        "Coat GPU receipt: {count} changed opaque pixels, ROI {roi:?}, sha256 {} vs {}",
        sha(a),
        sha(b)
    );
    count
}
// Legacy Explore preview deliberately projects only supported material properties.
fn actual_jay_source_scalar(raw: &[u8]) {
    let glb = m2m_glb::parse_glb(raw).unwrap();
    let json = glb.json();
    let material = json["materials"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"].as_str() == Some("jay.shades_red"))
        .unwrap();
    let textures = json["textures"].as_array().map_or(0, Vec::len);
    let (props, bindings) =
        m2m_glb_scene::project_gltf_dielectric(Some(material), textures).unwrap();
    let c = props.clearcoat.as_ref().unwrap();
    assert_eq!(c.factor, Some(FACTOR));
    assert_eq!(c.roughness_factor, Some(ROUGH));
    assert_eq!(
        mesh2motion_rust_fork_desktop_wgpu_renderer::PbrMaterial::scalar_clearcoat_from_gltf(
            Some(&props),
            &bindings
        )
        .unwrap(),
        COAT
    );
}

#[test]
#[ignore = "actual Vulkan source clearcoat ROI and zero-branch proof"]
fn actual_jay_clearcoat_scalar_shades_roi_and_zero_identity() {
    let root = root();
    let private = std::path::PathBuf::from(
        std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT").expect("authorized private static root"),
    );
    let model = std::fs::read(private.join("assets/human/variations/jay.glb")).unwrap();
    assert_eq!(
        sha(&model),
        "3273da3e250a3052aa95895d8e46543104ad4e51f17c03d17d0439a754726da4"
    );
    let source = std::fs::read(root.join("assets/human/animations/bow.glb")).unwrap();
    assert_eq!(
        sha(&source),
        "311e5421b721b62b8b7859919d8fa16987bf5354f2515f950b8597d8b35cf50d"
    );
    actual_jay_source_scalar(&model);
    // Raw source Bow pose, not GTK's contact/arm-warp/pelvis display adjustment.
    // The full GTK test owns verification of the display-adjusted version.
    let rig = SkinnedRig::load_bytes(&model, Some(&source)).unwrap();
    assert!(has_coat(&rig));
    let zero = neutral(&rig, 0.);
    let zero_rough = neutral(&rig, 1.);
    let mut shades = rig.clone();
    shades
        .material_parts
        .retain(|p| p.material.pbr.is_some_and(|m| m.clearcoat[0] > 0.));
    assert!(!shades.material_parts.is_empty());
    assert!(shades
        .material_parts
        .iter()
        .all(|p| p.material.pbr.unwrap().clearcoat == COAT));
    let t = 2.65;
    assert_eq!(rig.skin_matrices(t), zero.skin_matrices(t));
    assert_eq!(rig.indices, zero.indices);
    let mut r = renderer(512);
    let male = SkinnedRig::load(&root.join("assets/human/variations/base.glb"), None).unwrap();
    let baseline = render(&mut r, &male, 0., BODY);
    let mut changed = 0;
    for cam in [BODY, HEAD] {
        let coated = render(&mut r, &rig, t, cam);
        let uncoated = render(&mut r, &zero, t, cam);
        assert_eq!(
            uncoated,
            render(&mut r, &zero_rough, t, cam),
            "factor zero roughness identity"
        );
        let mask = render(&mut r, &shades, t, cam);
        changed += compare(&coated, &uncoated, Some(&mask), 512);
    }
    assert!(changed > 20, "actual source clearcoat was ignored");
    assert_eq!(
        baseline,
        render(&mut r, &neutral(&male, 1.), 0., BODY),
        "no-coat material byte identity"
    );
    r.dispose();
}
// Independent f64 reference computation for the controlled black/emission
// fixture, not a readback fed into the expectation.
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
fn unit(a: [f64; 3]) -> [f64; 3] {
    let n = dot(a, a).sqrt();
    a.map(|x| x / n)
}
fn layer_oracle(emissive: [f64; 3], normal: [f64; 3], light: f64, factor: f64) -> [u8; 4] {
    let v = [0., 0., 1.];
    let n = unit(normal);
    let alpha2 = ROUGH.powi(4);
    let radiance: f64 = [(unit([-2., 2., 2.]), 1.), (unit([2., 2., -2.]), 0.5)]
        .into_iter()
        .map(|(l, w)| {
            let h = unit(std::array::from_fn(|i| l[i] + v[i]));
            let nl = dot(n, l).max(0.);
            let nv = dot(n, v).max(0.0001);
            let nh = dot(n, h).max(0.);
            let d =
                alpha2 / (std::f64::consts::PI * (1. + nh * nh * (alpha2 - 1.)).powi(2)).max(1e-6);
            let vis = 0.5
                / (nl * (alpha2 + (1. - alpha2) * nv * nv).sqrt()
                    + nv * (alpha2 + (1. - alpha2) * nl * nl).sqrt())
                .max(1e-6);
            d * vis * nl * 0.184475 * light * w
        })
        .sum();
    let f = factor * (0.04 + 0.96 * (1. - dot(n, v).abs().clamp(0., 1.)).powi(5));
    let rgb = emissive.map(|x| (x * (1. - f) + radiance * f) * (2. / 0.6));
    let fit = [
        dot([0.59719, 0.35458, 0.04823], rgb),
        dot([0.07600, 0.90834, 0.01566], rgb),
        dot([0.02840, 0.13383, 0.83777], rgb),
    ]
    .map(|x| (x * (x + 0.0245786) - 0.000090537) / (x * (0.983729 * x + 0.432951) + 0.238081));
    let mut px = [255; 4];
    for (i, c) in [
        [1.60475, -0.53108, -0.07367],
        [-0.10208, 1.10813, -0.00605],
        [-0.00327, -0.07276, 1.07602],
    ]
    .iter()
    .enumerate()
    {
        let x = dot(*c, fit).clamp(0., 1.);
        px[i] = ((if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(0.41666) - 0.055
        }) * 255.)
            .round() as u8;
    }
    px
}
#[test]
#[ignore = "actual Vulkan controlled independent coat radiance and depth-order proof"]
fn actual_scalar_clearcoat_procedural_emission_depth_gpu() {
    use m2m_scene::AlphaMode;
    let mut rig = SkinnedRig::load(&root().join("assets/human/variations/base.glb"), None).unwrap();
    let mut mat = rig.material.clone();
    mat.base_color_factor = [0., 0., 0., 1.];
    mat.base_color_texture = None;
    mat.pbr_maps = std::array::from_fn(|_| None);
    mat.double_sided = false;
    let mut p = mat.pbr.unwrap();
    p.metallic = 0.;
    p.roughness = 0.5;
    p.alpha = AlphaMode::Opaque;
    p.unlit = false;
    p.dielectric_specular = [0.; 4];
    p.dielectric_source = [0.; 4];
    p.source_specular_maps = [false; 2];
    p.clearcoat = [0., ROUGH as f32];
    mat.pbr = Some(p);
    let mut far = mat.clone();
    far.base_color_factor = [0., 0., 1., 1.];
    far.pbr.as_mut().unwrap().unlit = true;
    let mut vtx = rig.vertices[0];
    vtx.joints = [0; 4];
    vtx.weights = [1., 0., 0., 0.];
    vtx.color = [1.; 4];
    vtx.tangent = [0.; 4];
    vtx.pbr_uv = [[0.; 2]; 6];
    rig.vertices.clear();
    rig.indices.clear();
    for depth in [0.5, 0.] {
        for position in [[-0.8, -0.8, depth], [0.8, -0.8, depth], [0., 0.8, depth]] {
            vtx.position = position;
            rig.indices.push(rig.vertices.len() as u32);
            rig.vertices.push(vtx);
        }
    }
    let mut r = renderer(129);
    let pose = vec![Mat4::identity().to_array(); rig.joint_count()];
    let eye = [0., 0., 3.];
    let view = Mat4::orthographic(-1., 1., -1., 1., 0.1, 10.)
        .unwrap()
        .multiply(Mat4::look_at(eye, [0., 0., 0.], [0., 1., 0.]).unwrap())
        .to_array();
    let mut cap = |rig: &SkinnedRig, light: f64| {
        r.load_rig(rig.clone()).unwrap();
        r.set_light_strength(light as f32).unwrap();
        r.set_pose(pose.clone()).unwrap();
        r.set_view_proj(view);
        r.set_camera_position(eye).unwrap();
        r.capture_frame().unwrap().rgba
    };
    let center =
        |px: &[u8]| <[u8; 4]>::try_from(&px[(64 * 129 + 64) * 4..(64 * 129 + 64) * 4 + 4]).unwrap();
    let direct = unit([
        -2. / 3f64.sqrt() / 2.,
        2. / 3f64.sqrt() / 2.,
        1. + 1. / 3f64.sqrt(),
    ]);
    for (emission, normal, light) in [
        ([0.16, 0.06, 0.025], unit([0.979795897, 0., 0.2]), 0.1),
        ([0.; 3], direct, 10.),
    ] {
        for v in &mut rig.vertices {
            v.normal = normal.map(|x| x as f32);
        }
        mat.pbr.as_mut().unwrap().emissive = emission.map(|x| x as f32);
        mat.pbr.as_mut().unwrap().clearcoat = [0., ROUGH as f32];
        rig.material = mat.clone();
        rig.material_parts = vec![MaterialPart {
            indices: 0..3,
            material: mat.clone(),
        }];
        let zero = cap(&rig, light);
        mat.pbr.as_mut().unwrap().clearcoat = [1., ROUGH as f32];
        rig.material = mat.clone();
        rig.material_parts[0].material = mat.clone();
        let coated = cap(&rig, light);
        for (frame, factor) in [(&zero, 0.), (&coated, 1.)] {
            let expected = layer_oracle(emission, normal, light, factor);
            let actual = center(frame);
            println!(
                "controlled coat {factor}, actual {actual:?}, independent expected {expected:?}"
            );
            assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3));
        }
        assert!(compare(&zero, &coated, None, 129) > 100);
        assert_ne!(center(&zero), center(&coated));
        // Occlusion witness: far opaque blue must not leak into coated near
        // triangle, regardless of material draw order. This tests the real
        // depth attachment's visible behavior, not inaccessible depth bytes.
        rig.material_parts.push(MaterialPart {
            indices: 3..6,
            material: far.clone(),
        });
        assert_eq!(center(&cap(&rig, light)), center(&coated));
        rig.material_parts.reverse();
        assert_eq!(center(&cap(&rig, light)), center(&coated));
        rig.material_parts.truncate(1);
        assert_eq!(center(&cap(&rig, light)), [0, 0, 255, 255]);
    }
    r.dispose();
}
