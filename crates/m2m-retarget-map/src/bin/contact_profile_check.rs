//! Offline source profile qualification. All skin measurements and world
//! transforms come from the independent Three observer, never production solve.
use m2m_retarget_map::{
    contact_constraint::{
        corrected_local_rotations, solve_target, surface_normal_refinement, Arm, ArmRotations,
        ContactCorrection, Limits, SurfaceEvidence,
    },
    motion::{Quat, Vec3},
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, path::Path};
#[derive(Deserialize)]
struct Packet {
    #[serde(rename = "sourceDuration")]
    duration: f64,
    frames: Vec<u32>,
    models: BTreeMap<String, Model>,
}
#[derive(Deserialize)]
struct Model {
    file: String,
    frames: Option<BTreeMap<String, Frame>>,
}
#[derive(Deserialize)]
struct Frame {
    baseline: Surface,
    landmark: Surface,
    refined: Option<Refined>,
}
#[derive(Deserialize, Clone, Copy)]
struct Surface {
    #[serde(rename = "overlapRays")]
    rays: u32,
    min: Option<f64>,
    p10: Option<f64>,
    median: Option<f64>,
    max: Option<f64>,
    penetrating: u32,
}
impl Surface {
    fn evidence(self) -> SurfaceEvidence {
        SurfaceEvidence {
            overlapping_rays: self.rays,
            total_rays: 289,
            minimum: self.min.unwrap(),
            p10: self.p10.unwrap(),
            median: self.median.unwrap(),
            maximum: self.max.unwrap(),
        }
    }
}
#[derive(Deserialize)]
struct Input {
    arm: [Vec3; 3],
    world_quaternions: [Quat; 3],
    parent_world_quaternions: [Quat; 3],
    target: Vec3,
}
#[derive(Deserialize)]
struct Refined {
    depth: f64,
    input: Input,
    surface: Surface,
    local_quaternions: [Quat; 3],
    original_quaternions: [Quat; 3],
}
fn dot(a: Quat, b: Quat) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn angle(a: Quat, b: Quat) -> f64 {
    let v = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
    2. * v.abs().clamp(0., 1.).acos().to_degrees()
}
fn sha(path: &Path) -> String {
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn main() {
    let args: Vec<_> = env::args().collect();
    assert_eq!(args.len(), 5);
    let root = Path::new(&args[1]);
    let assets = root.join("native-assets/assets/human");
    let mut profiles = BTreeMap::<String, Value>::new();
    let mut metrics = BTreeMap::<String, Value>::new();
    let mut total = 0;
    let mut max_oracle = 0_f64;
    let mut max_surface = 0_f64;
    let mut global_upper = 0_f64;
    let mut global_lower = 0_f64;
    let mut global_temporal = 0_f64;
    for file in &args[2..4] {
        let p: Packet = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(p.frames, (0..=110).collect::<Vec<_>>());
        let reference = p.models["reference"].frames.as_ref().unwrap();
        for (model, v) in &p.models {
            if model == "reference" || model == "base" || v.frames.is_none() {
                continue;
            }
            let rows = v.frames.as_ref().unwrap();
            assert_eq!(rows.len(), 111);
            let mut tracks: [Vec<f32>; 3] = std::array::from_fn(|_| Vec::with_capacity(444));
            let mut prev: Option<[Quat; 3]> = None;
            let mut prev_original: Option<[Quat; 3]> = None;
            let mut max_angle = 0_f64;
            let mut max_upper = 0_f64;
            let mut max_lower = 0_f64;
            let mut max_temporal = 0_f64;
            let mut max_source_temporal = 0_f64;
            let mut max_p10 = 0_f64;
            let mut min_rays = 289;
            let mut max_penetration = 0_f64;
            for frame in &p.frames {
                let key = frame.to_string();
                let r = &rows[&key];
                let q = r
                    .refined
                    .as_ref()
                    .unwrap_or_else(|| panic!("{model} frame {frame} no surface correction"));
                let source = reference[&key].baseline;
                let delta = surface_normal_refinement(source.evidence(), r.landmark.evidence(), 1.)
                    .unwrap_or_else(|e| panic!("{model} frame {frame}: {e:?}"));
                assert!((delta - q.depth).abs() < 1e-12);
                let limits = Limits {
                    identity_fraction: 0.,
                    max_upper_radians: 1.55,
                    max_lower_radians: 1.55,
                };
                let [shoulder, elbow, wrist] = q.input.arm;
                let correction = solve_target(
                    Arm {
                        shoulder,
                        elbow,
                        wrist,
                    },
                    q.input.target,
                    limits,
                )
                .unwrap_or_else(|e| panic!("{model} frame {frame}: {e:?}"));
                if let ContactCorrection::Corrected {
                    upper_radians,
                    lower_radians,
                    ..
                } = correction
                {
                    max_upper = max_upper.max(upper_radians.to_degrees());
                    max_lower = max_lower.max(lower_radians.to_degrees());
                }
                let mut local = corrected_local_rotations(
                    ArmRotations {
                        original_local: q.original_quaternions,
                        world: q.input.world_quaternions,
                        parent_world: q.input.parent_world_quaternions,
                    },
                    correction,
                )
                .unwrap_or_else(|e| panic!("{model} frame {frame}: {e:?}"));
                for i in 0..3 {
                    let err = angle(local[i], q.local_quaternions[i]);
                    max_angle = max_angle.max(err);
                    assert!(
                        err < 0.1,
                        "{model} frame {frame} joint {i} Rust-vs-Three difference {err}"
                    );
                    if let Some(old) = prev {
                        if dot(old[i], local[i]) < 0. {
                            local[i] = local[i].map(|v| -v);
                        }
                        max_temporal = max_temporal.max(angle(old[i], local[i]));
                    }
                    if let Some(old) = prev_original {
                        max_source_temporal =
                            max_source_temporal.max(angle(old[i], q.original_quaternions[i]));
                    }
                    tracks[i].extend(local[i].map(|v| v as f32));
                }
                prev = Some(local);
                prev_original = Some(q.original_quaternions);
                let gap = (q.surface.p10.unwrap() - source.p10.unwrap()).abs();
                max_p10 = max_p10.max(gap);
                min_rays = min_rays.min(q.surface.rays);
                max_penetration = max_penetration
                    .max(f64::from(q.surface.penetrating) / f64::from(q.surface.rays));
                assert!(gap<0.005 && q.surface.rays>=16 && max_penetration<0.15,"{model} frame {frame}: surface gap {gap}, rays {}, penetration {max_penetration}",q.surface.rays);
                total += 1;
            }
            max_oracle = max_oracle.max(max_angle);
            max_surface = max_surface.max(max_p10);
            global_upper = global_upper.max(max_upper);
            global_lower = global_lower.max(max_lower);
            global_temporal = global_temporal.max(max_temporal);
            let m = json!({"max_rust_three_angle_degrees":max_angle,"max_upper_degrees":max_upper,"max_lower_degrees":max_lower,"max_adjacent_delta_degrees":max_temporal,"max_original_adjacent_delta_degrees":max_source_temporal,"max_surface_p10_error":max_p10,"min_overlap_rays":min_rays,"max_penetrating_fraction":max_penetration});
            println!("{model} {m}");
            assert!(profiles.insert(model.clone(),json!({"model_sha256":sha(&assets.join(&v.file)),"tracks":tracks,"duration":p.duration})).is_none());
            metrics.insert(model.clone(), m);
        }
    }
    assert_eq!(profiles.len(), 28);
    assert_eq!(total, 3108);
    let summary = json!({"profiles":profiles.len(),"rows":total,"max_rust_three_angle_degrees":max_oracle,"max_surface_error":max_surface,"max_upper_degrees":global_upper,"max_lower_degrees":global_lower,"max_adjacent_delta_degrees":global_temporal,"per_model":metrics});
    println!("CONTACT PROFILE SOURCE SUMMARY {summary}");
    let out = json!({"schema":"m2m-contact-profile/v1","source_clip":"assets/human/animations/bow.glb","source_sha256":sha(&assets.join("animations/bow.glb")),"fps":30,"frame_count":111,"track_names":["upperarm_l.quaternion","lowerarm_l.quaternion","hand_l.quaternion"],"profiles":profiles,"summary":summary});
    fs::write(&args[4], serde_json::to_string(&out).unwrap() + "\n").unwrap();
}
