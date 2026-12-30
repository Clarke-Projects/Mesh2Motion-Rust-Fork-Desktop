// Scratch native GPU acceptance tests for the clearcoat scalar patch.
// Copy to m2m-ui-gtk4/tests/clearcoat_native.rs only after the owner has claimed it.
// No runtime or asset changes. Actual source geometry and texture bytes pinned.
use m2m_retarget_map::bow_contact_profiles;
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::display_adjustment::sha;
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::{load_display, DisplayAdjustment},
    import_scene::ImportedModel,
    remix_core::PrivateClip,
    retarget::NativeRetarget,
    rigging::RiggingDraft,
};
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
    let assets = Assets::open(&root).unwrap();
    let human = assets.rig(SkeletonType::Human);
    let jay = human
        .model_variations
        .iter()
        .find(|v| v.name == "jay")
        .unwrap();
    let model = std::fs::read(assets.path(&jay.model_file).unwrap()).unwrap();
    assert_eq!(
        sha(&model),
        "3273da3e250a3052aa95895d8e46543104ad4e51f17c03d17d0439a754726da4"
    );
    actual_jay_source_scalar(&model);
    let source = std::fs::read(assets.path(bow_contact_profiles::SOURCE_ID).unwrap()).unwrap();
    assert_eq!(sha(&source), bow_contact_profiles::SOURCE_SHA256);
    let rig = load_display(
        &model,
        &source,
        &DisplayAdjustment {
            source_id: bow_contact_profiles::SOURCE_ID.into(),
            variant_id: Some(jay.name.clone()),
            tracking_bone: human.position_tracking_bone_name.clone(),
            arm_warp: jay.expand_arms,
            pelvis_scale: jay.pelvis_position_scale,
        },
    )
    .unwrap();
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
fn source_factor(bytes: &[u8], name: &str) {
    let s = m2m_glb_scene::decode(bytes, &Default::default()).unwrap();
    let p = s.scene().materials.iter().find(|m| m.name == name).unwrap();
    let c = p.gltf.as_ref().unwrap().clearcoat.as_ref().unwrap();
    assert!((c.factor.unwrap() - FACTOR).abs() < 1e-8);
    assert!((c.roughness_factor.unwrap() - ROUGH).abs() < 1e-8);
}
// Create an exact source fixture by changing only the GLB JSON material extension.
// The original binary payload, other material fields, and mesh bytes remain unchanged.
fn coat_static(raw: &[u8]) -> (Vec<u8>, String) {
    let n = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&raw[20..20 + n]).unwrap();
    let name = json["materials"][0]["name"].as_str().unwrap().to_owned();
    if json["extensionsUsed"].is_null() {
        json["extensionsUsed"] = serde_json::json!([]);
    }
    json["extensionsUsed"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("KHR_materials_clearcoat"));
    json["materials"][0]["extensions"]["KHR_materials_clearcoat"] =
        serde_json::json!({"clearcoatFactor":FACTOR,"clearcoatRoughnessFactor":ROUGH});
    let mut j = serde_json::to_vec(&json).unwrap();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let mut out = raw[..12].to_vec();
    out.extend_from_slice(&(j.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend(j);
    out.extend_from_slice(&raw[20 + n..]);
    let len = out.len() as u32;
    out[8..12].copy_from_slice(&len.to_le_bytes());
    (out, name)
}
#[test]
#[ignore = "actual Vulkan Create and Retarget source preservation and effect"]
fn actual_scalar_clearcoat_create_retarget_gpu_effect() {
    let root = root();
    let assets = Assets::open(&root).unwrap();
    let raw = std::fs::read(root.join("test-files/human-small.glb")).unwrap();
    assert_eq!(
        sha(&raw),
        "78b42cfcc8ca8865396c18898a32e732ce35c24423c04afd381eac98903a8ced"
    );
    let (coat, name) = coat_static(&raw);
    source_factor(&coat, &name);
    let temp = PrivateClip::new(&coat).unwrap();
    let imported = ImportedModel::open(temp.path()).unwrap();
    let mut draft = RiggingDraft::prepare(&assets, imported, SkeletonType::Human).unwrap();
    assert!(has_coat(&draft.preview));
    let mut r = renderer(384);
    r.set_light_strength(10.).unwrap();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in &draft.preview.vertices {
        for i in 0..3 {
            lo[i] = lo[i].min(v.position[i]);
            hi[i] = hi[i].max(v.position[i]);
        }
    }
    let c = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
    let d = (0..3).map(|i| hi[i] - lo[i]).fold(0., f32::max);
    let cam = ([c[0] + d * 0.1, c[1] + d * 0.1, c[2] + d * 2.5], c, 0.65);
    let a = render(&mut r, &draft.preview, 0., cam);
    let b = render(&mut r, &neutral(&draft.preview, 0.), 0., cam);
    assert!(
        compare(&a, &b, None, 384) > 20,
        "Create source material GPU coat"
    );
    draft.bind().unwrap();
    let exported = draft.export_full_skin().unwrap();
    source_factor(&exported, &name);
    assert!(has_coat(&SkinnedRig::load_bytes(&exported, None).unwrap()));
    // Strict Retarget uses the actual Create export, not original Jay:
    // Jay's optional unsupported sheen/anisotropy extensions must remain refused.
    let target = PrivateClip::new(&exported).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let owner = NativeRetarget::open(&assets, target.path(), &clip).unwrap();
    assert!(has_coat(&owner.target));
    let a = render(&mut r, &owner.target, 0., cam);
    let b = render(&mut r, &neutral(&owner.target, 0.), 0., cam);
    assert!(
        compare(&a, &b, None, 384) > 5,
        "Retarget source material GPU coat"
    );
    let bake = owner.bake(&assets, &clip).unwrap();
    let exported = owner.export_full(&bake).unwrap();
    source_factor(&exported, &name);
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
