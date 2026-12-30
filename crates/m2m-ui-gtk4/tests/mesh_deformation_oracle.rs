use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::{load_display, sha, DisplayAdjustment},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    FloorGridSettings, Interpolation, Mat4, NativeRenderer, RendererConfig,
};
use serde_json::{json, Value};
use std::{io::Write, path::Path};

/// Exact player frame is floor(time*30). Midpoint in the reported frame.
/// Both shadow captures and the independent CPU geometry receipt consume the
/// actual same per-variation display adjustment used by Explore.
#[test]
#[ignore = "actual private Vulkan/Three vertex-parity witness"]
fn actual_reported_deformations_and_shadow_pairs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let output = std::path::PathBuf::from(std::env::var_os("M2M_DEFORMATION_QA_OUTPUT").unwrap());
    assert!(
        output.is_dir()
            && output
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("native-deformation-")
    );
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 1024,
        height: 768,
        max_frames: 1,
    })
    .unwrap();
    let cases = [
        (
            "sintel-bow45",
            SkeletonType::Human,
            "sintel",
            "Bow",
            45.5,
            [0.25, 1.58, 2.6],
            [0., 1.35, 0.],
            24.,
        ),
        (
            "sintel-bow92",
            SkeletonType::Human,
            "sintel",
            "Bow",
            92.5,
            [0.25, 1.58, 2.6],
            [0., 1.35, 0.],
            24.,
        ),
        (
            "jay-bow79",
            SkeletonType::Human,
            "jay",
            "Bow",
            79.5,
            [0.4, 1.9, 3.8],
            [0., 1.0, 0.],
            32.,
        ),
        (
            "gold-ground11",
            SkeletonType::Human,
            "base",
            "Attack_Ground_Pound",
            11.5,
            [0.2, 2.2, -4.],
            [0., 1., 0.],
            38.,
        ),
        (
            "eagle-idle7",
            SkeletonType::Bird,
            "eagle",
            "Idle",
            7.5,
            [0., 1.2, 6.],
            [0., 0.35, 0.],
            45.,
        ),
        (
            "seagull-idle7",
            SkeletonType::Bird,
            "seagull",
            "Idle",
            7.5,
            [0., 1.1, 4.],
            [0., 0.4, 0.],
            34.,
        ),
    ];
    for (name, family, variant, clip_name, frame, eye, target, fov) in cases {
        let entry = assets.rig(family);
        let v = entry
            .model_variations
            .iter()
            .find(|v| v.name == variant)
            .unwrap();
        let model_path = assets.path(&v.model_file).unwrap();
        let model = std::fs::read(&model_path).unwrap();
        let clip = assets
            .clips(family, PreviewTheme::Dark)
            .unwrap()
            .into_iter()
            .find(|c| c.id == clip_name)
            .unwrap();
        let source = std::fs::read(&clip.file).unwrap();
        let adjustment = DisplayAdjustment {
            source_id: clip.animation.file,
            variant_id: Some(variant.into()),
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: v.expand_arms,
            pelvis_scale: v.pelvis_position_scale,
        };
        let rig = load_display(&model, &source, &adjustment).unwrap();
        let time = (frame / 30.0_f32).min(rig.duration());
        let pose = rig.skin_matrices(time);
        let tracks=rig.animation.as_ref().unwrap().tracks.iter().flat_map(|(name,node)|{
            let mut rows:Vec<Value>=Vec::new();
            macro_rules! track {($field:ident,$property:literal)=>{
               if let Some(t)=&node.$field {rows.push(json!({"name":format!("{name}.{}",$property),"times":t.times,"values":t.values.iter().flatten().copied().collect::<Vec<_>>(),"step":t.interpolation==Interpolation::Step}));}
            }}
            track!(rotations,"quaternion");track!(translations,"position");track!(scales,"scale");
            rows
        }).collect::<Vec<_>>();
        let mut posed = Vec::with_capacity(rig.vertices.len());
        let mut rest = Vec::with_capacity(rig.vertices.len());
        for v in &rig.vertices {
            let mut out = [0f32; 3];
            for (&j, w) in v.joints.iter().zip(v.weights) {
                let q = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                for i in 0..3 {
                    out[i] += q[i] * w;
                }
            }
            assert!(out.iter().all(|v| v.is_finite()));
            rest.push(v.position);
            posed.push(out);
        }
        let receipt = json!({"name":name,"family":family.key(),"variant":variant,"model":model_path,"model_sha":sha(&model),"clip":clip.file,"source_sha":sha(&source),"time":time,"duration":rig.duration(),"tracks":tracks,"rest":rest,"posed":posed,"indices":rig.indices});
        std::fs::write(
            output.join(format!("{name}.json")),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let vp = Mat4::perspective((fov as f32).to_radians(), 1024. / 768., 0.1, 10000.)
            .unwrap()
            .multiply(Mat4::look_at(eye, target, [0., 1., 0.]).unwrap())
            .to_array();
        renderer.load_rig(rig).unwrap();
        renderer.set_pose(pose).unwrap();
        renderer.set_view_proj(vp);
        renderer.set_camera_position(eye).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        for (label, strength) in [("shadow-on", 1.), ("shadow-off", 0.)] {
            renderer.set_shadow_strength(strength).unwrap();
            let frame = renderer.capture_frame().unwrap();
            let mut f = std::fs::File::create(output.join(format!("{name}-{label}.pam"))).unwrap();
            write!(
                f,
                "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
                frame.info.width, frame.info.height
            )
            .unwrap();
            f.write_all(&frame.rgba).unwrap();
        }
        println!("{name}: actual vertex receipt at {time}");
    }
    renderer.dispose();
}

/// Test-only source witness: a sparse pre-skin POSITION morph at the exact
/// reported Gold Ground Pound frame. This is not a production correction;
/// visual approval, normal and standard format morph animation gates remain.
#[test]
fn gold_shoulder_corrective_morph_source_witness() {
    use m2m_skin_core::corrective_morph::solve_linear_position_delta;
    let witness: Value =
        serde_json::from_str(include_str!("fixtures/gold-ground11-morph-witness.json")).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let historical = m2m_rig_catalog::bundled_catalog().unwrap();
    let v = historical
        .by_skeleton_type(SkeletonType::Human)
        .unwrap()
        .model_variations
        .iter()
        .find(|v| v.name == "base")
        .unwrap();
    let model = std::fs::read(assets.path(&v.model_file).unwrap()).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Attack_Ground_Pound")
        .unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    assert_eq!(sha(&model), witness["modelSha"].as_str().unwrap());
    assert_eq!(sha(&source), witness["sourceSha"].as_str().unwrap());
    let rig = load_display(
        &model,
        &source,
        &DisplayAdjustment {
            source_id: clip.animation.file,
            variant_id: Some(v.name.clone()),
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: v.expand_arms,
            pelvis_scale: v.pelvis_position_scale,
        },
    )
    .unwrap();
    assert_eq!(rig.vertices.len(), 7399);
    let mut deltas = vec![[0_f64; 3]; rig.vertices.len()];
    let keys = witness["timeBasis"]["times"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_f64().unwrap() as f32)
        .collect::<Vec<_>>();
    let peak = rig.skin_matrices(keys[1]);
    for row in witness["positionTargets"].as_array().unwrap() {
        let i = row["vertex"].as_u64().unwrap() as usize;
        let delta: [f64; 3] = std::array::from_fn(|k| row["delta"][k].as_f64().unwrap());
        let v = &rig.vertices[i];
        let linear = v.joints.map(|j| {
            let m = peak[j as usize];
            [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]].map(f64::from)
        });
        let weights = v.weights.map(f64::from);
        let posed_delta = std::array::from_fn(|r| {
            (0..4)
                .map(|j| {
                    weights[j]
                        * (linear[j][r] * delta[0]
                            + linear[j][r + 3] * delta[1]
                            + linear[j][r + 6] * delta[2])
                })
                .sum()
        });
        let solved =
            solve_linear_position_delta(linear, weights, posed_delta, 0.00501, 0.012).unwrap();
        assert!(solved.iter().zip(delta).all(|(a, b)| (a - b).abs() < 1e-10));
        deltas[i] = solved;
    }
    let len = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let sub = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|i| a[i] - b[i]);
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let posed = |time: f32, weight: f64| {
        let pose = rig.skin_matrices(time);
        rig.vertices
            .iter()
            .zip(&deltas)
            .map(|(v, d)| {
                let rest: [f32; 3] =
                    std::array::from_fn(|k| (f64::from(v.position[k]) + d[k] * weight) as f32);
                let mut out = [0_f64; 3];
                for (&j, w) in v.joints.iter().zip(v.weights) {
                    let p = Mat4::from_array(pose[j as usize]).transform_point(rest);
                    for k in 0..3 {
                        out[k] += f64::from(p[k]) * f64::from(w);
                    }
                }
                out
            })
            .collect::<Vec<_>>()
    };
    let rest = rig
        .vertices
        .iter()
        .map(|v| v.position.map(f64::from))
        .collect::<Vec<_>>();
    for step in 0..=16 {
        let time = keys[0] + (keys[2] - keys[0]) * (step as f32 / 16.);
        let weight = 1. - (step as f64 / 8. - 1.).abs();
        let before = posed(time, 0.);
        let after = posed(time, weight);
        assert!(before
            .iter()
            .zip(&after)
            .all(|(&a, &b)| len(sub(a, b)) <= 0.00501));
        for tri in rig.indices.as_chunks::<3>().0 {
            let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            if ids.iter().all(|&i| deltas[i] == [0.; 3]) {
                continue;
            }
            let n0 = cross(
                sub(before[ids[1]], before[ids[0]]),
                sub(before[ids[2]], before[ids[0]]),
            );
            let n1 = cross(
                sub(after[ids[1]], after[ids[0]]),
                sub(after[ids[2]], after[ids[0]]),
            );
            assert!(dot(n0, n1) > 0. && len(n1) >= 0.1 * len(n0));
            for k in 0..3 {
                let a = ids[k];
                let b = ids[(k + 1) % 3];
                let r = len(sub(rest[a], rest[b]));
                if r < 0.004 {
                    continue;
                }
                let old = len(sub(before[a], before[b])) / r;
                let new = len(sub(after[a], after[b])) / r;
                if old >= 0.35 {
                    assert!(new >= 0.34999);
                } else {
                    assert!(new >= old - 0.00101);
                }
                if old <= 2.5 {
                    assert!(new <= 2.50001);
                }
            }
        }
        if step == 8 {
            for (a, b) in [(1118, 1094), (4743, 4767), (762, 803)] {
                let r = len(sub(rest[a], rest[b]));
                let old = len(sub(before[a], before[b])) / r;
                let new = len(sub(after[a], after[b])) / r;
                println!("actual Gold edge {a}/{b}: {old:.5} -> {new:.5}");
                assert!(old < 0.21 && new > 0.35);
            }
        }
    }
    if let Some(output) = std::env::var_os("M2M_GOLD_MORPH_QA_OUTPUT") {
        let output = std::path::PathBuf::from(output);
        assert!(
            output.is_dir()
                && output
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("native-deformation-")
        );
        let mut renderer = NativeRenderer::new(RendererConfig {
            width: 1024,
            height: 768,
            max_frames: 1,
        })
        .unwrap();
        let eye = [0.2, 1.8, -2.6];
        let target = [0., 1.45, 0.];
        let vp = Mat4::perspective(30_f32.to_radians(), 1024. / 768., 0.1, 10000.)
            .unwrap()
            .multiply(Mat4::look_at(eye, target, [0., 1., 0.]).unwrap())
            .to_array();
        renderer.set_view_proj(vp);
        renderer.set_camera_position(eye).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        for (label, weight) in [("raw", 0.), ("position-morph", 1.)] {
            let mut snapshot = rig.clone();
            for (v, d) in snapshot.vertices.iter_mut().zip(&deltas) {
                for (p, delta) in v.position.iter_mut().zip(d) {
                    *p = (f64::from(*p) + delta * weight) as f32;
                }
            }
            renderer.load_rig(snapshot).unwrap();
            renderer.set_pose(peak.clone()).unwrap();
            renderer.set_view_proj(vp);
            renderer.set_camera_position(eye).unwrap();
            for (shadow_label, strength) in [("shadow-on", 1.), ("shadow-off", 0.)] {
                renderer.set_shadow_strength(strength).unwrap();
                let frame = renderer.capture_frame().unwrap();
                let mut f =
                    std::fs::File::create(output.join(format!("gold-{label}-{shadow_label}.pam")))
                        .unwrap();
                write!(
                    f,
                    "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
                    frame.info.width, frame.info.height
                )
                .unwrap();
                f.write_all(&frame.rgba).unwrap();
            }
        }
        renderer.dispose();
    }
}

#[test]
#[ignore = "private visual comparison of unqualified candidate, not active code"]
fn eagle_distal_private_visual_comparison() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::ChannelTrack;
    let file = std::env::var_os("M2M_EAGLE_VISUAL_PROFILE").unwrap();
    let data = std::fs::read(file).unwrap();
    assert_eq!(
        sha(&data),
        "94c67c5b773ddf9780280a3d0da80d0f21df69d31fca1c7f331f19867de9aeda"
    );
    let profile: Value = serde_json::from_slice(&data).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Bird);
    let v = entry
        .model_variations
        .iter()
        .find(|v| v.name == "eagle")
        .unwrap();
    let model = std::fs::read(assets.path(&v.model_file).unwrap()).unwrap();
    assert_eq!(sha(&model), profile["sourceModelSha256"].as_str().unwrap());
    let mut renderer = NativeRenderer::new(RendererConfig {
        width: 1024,
        height: 768,
        max_frames: 1,
    })
    .unwrap();
    let output = std::path::PathBuf::from(std::env::var_os("M2M_DEFORMATION_QA_OUTPUT").unwrap());
    assert!(
        output.is_dir()
            && output
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("native-deformation-")
    );
    for label in ["Idle", "Walk"] {
        let clip = assets
            .clips(SkeletonType::Bird, PreviewTheme::Dark)
            .unwrap()
            .into_iter()
            .find(|x| x.id == label)
            .unwrap();
        let source = std::fs::read(&clip.file).unwrap();
        let p = profile["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["clip"].as_str().unwrap().eq_ignore_ascii_case(label))
            .unwrap();
        assert_eq!(sha(&source), p["sourceSha256"].as_str().unwrap());
        let raw = load_display(
            &model,
            &source,
            &DisplayAdjustment {
                source_id: clip.animation.file,
                variant_id: Some(v.name.clone()),
                tracking_bone: entry.position_tracking_bone_name.clone(),
                arm_warp: v.expand_arms,
                pelvis_scale: v.pelvis_position_scale,
            },
        )
        .unwrap();
        let mut candidate = raw.clone();
        let times = p["times"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_f64().unwrap() as f32)
            .collect::<Vec<_>>();
        let names = p["trackNames"].as_array().unwrap();
        assert_eq!(names.len(), 14);
        for (i, name) in names.iter().enumerate() {
            let name = name.as_str().unwrap().strip_suffix(".quaternion").unwrap();
            assert!(
                name.starts_with("wing_3_")
                    || name.starts_with("wing_4_")
                    || name.starts_with("wing_5_")
                    || name.starts_with("wing_feather_1_")
                    || name.starts_with("wing_feather_2_")
            );
            let vec = p["tracks"][i]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_f64().unwrap() as f32)
                .collect::<Vec<_>>();
            let (values, remainder) = vec.as_chunks::<4>();
            assert!(remainder.is_empty() && values.len() == times.len());
            candidate
                .animation
                .as_mut()
                .unwrap()
                .tracks
                .get_mut(name)
                .unwrap()
                .rotations = Some(ChannelTrack {
                times: times.clone(),
                values: values.to_vec(),
                interpolation: Interpolation::Linear,
            });
        }
        for (pose_label, rig) in [("raw", raw), ("distal", candidate)] {
            let pose = rig.skin_matrices(0.25);
            renderer.load_rig(rig).unwrap();
            renderer.set_pose(pose).unwrap();
            renderer
                .set_floor_grid(FloorGridSettings {
                    visible: false,
                    ..Default::default()
                })
                .unwrap();
            for (angle, eye) in [
                ("front", [0., 0.9, 4.2]),
                ("side", [4.2, 0.9, 0.]),
                ("three-quarter", [2.8, 1.3, 3.2]),
            ] {
                let target = [0., 0.45, 0.];
                let vp = Mat4::perspective(38_f32.to_radians(), 1024. / 768., 0.1, 10000.)
                    .unwrap()
                    .multiply(Mat4::look_at(eye, target, [0., 1., 0.]).unwrap())
                    .to_array();
                renderer.set_view_proj(vp);
                renderer.set_camera_position(eye).unwrap();
                let frame = renderer.capture_frame().unwrap();
                let mut f = std::fs::File::create(
                    output.join(format!("eagle-{label}-{pose_label}-{angle}.pam")),
                )
                .unwrap();
                write!(
                    f,
                    "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
                    frame.info.width, frame.info.height
                )
                .unwrap();
                f.write_all(&frame.rgba).unwrap();
            }
        }
    }
    renderer.dispose();
}
