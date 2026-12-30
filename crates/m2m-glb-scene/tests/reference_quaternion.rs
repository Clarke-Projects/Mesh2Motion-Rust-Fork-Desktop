//! Independent source-only test, no production normalize or renderer changes.
use m2m_glb_scene::{decode, ImportLimits};
use m2m_scene::{BindingId, Limits, NodeId, RepresentableTrs};
use serde_json::Value;
use std::collections::BTreeSet;

fn vecn<const N: usize>(node: &Value, key: &str, default: [f64; N]) -> [f64; N] {
    node.get(key)
        .map_or(default, |v| std::array::from_fn(|i| v[i].as_f64().unwrap()))
}

#[test]
fn actual_canonical_decode_and_cpu_skin_normalized_copy_matches_three_delta_oracle() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let evidence = include_str!(
        "fixtures/reference-quaternion-source-results.jsonl"
    );
    let mut total = (0, 0);
    for line in evidence.lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let rig = row["rig"].as_str().unwrap();
        let bytes =
            std::fs::read(root.join(format!("native-assets/assets/{rig}/model.glb")))
                .unwrap();
        let parsed = m2m_glb::parse_glb(&bytes).unwrap();
        let raw = decode(&bytes, &ImportLimits::default()).unwrap();
        let mut copy = raw.scene().clone();
        let joints: BTreeSet<_> = copy
            .skins
            .iter()
            .flat_map(|skin| skin.joints.iter().copied())
            .collect();
        assert_eq!(joints.len(), row["joints"].as_u64().unwrap() as usize);
        assert_eq!(
            copy.nodes.len(),
            row["modelSourceNodes"].as_u64().unwrap() as usize
        );
        for joint in joints {
            let source = &parsed.json()["nodes"][joint.index()];
            let mut rotation = vecn(source, "rotation", [0., 0., 0., 1.]);
            let length = rotation.iter().map(|q| q * q).sum::<f64>().sqrt();
            rotation.iter_mut().for_each(|q| *q /= length);
            let trs = RepresentableTrs {
                rotation,
                translation: vecn(source, "translation", [0.; 3]),
                scale: vecn(source, "scale", [1.; 3]),
            };
            copy.nodes[joint.index()].local = trs.affine();
        }
        let normalized = copy.validate(&Limits::default()).unwrap();
        let worlds = |v: &m2m_scene::ValidatedScene| {
            (0..v.scene().nodes.len())
                .map(|i| v.world(NodeId::new(i as u32)).unwrap())
                .collect::<Vec<_>>()
        };
        let raw_world = worlds(&raw);
        let normalized_world = worlds(&normalized);
        let matrix_delta = raw_world
            .iter()
            .zip(&normalized_world)
            .map(|(a, b)| a.max_abs_difference(*b))
            .fold(0., f64::max);
        let expected = row["rawVsNormalizedWorldMax"].as_f64().unwrap();
        assert!(
            (matrix_delta - expected).abs() < 2e-13,
            "{rig} matrix {matrix_delta:.12e} != {expected:.12e}"
        );
        assert!(raw
            .scene()
            .skins
            .iter()
            .zip(&normalized.scene().skins)
            .all(|(a, b)| a.inverse_bind_palette == b.inverse_bind_palette));
        let mut points = 0;
        let mut max_delta: f64 = 0.;
        for (binding_id, binding) in raw.scene().bindings.iter().enumerate() {
            let id = BindingId::new(binding_id as u32);
            for &primitive in &raw.scene().meshes[binding.mesh.index()].primitives {
                for point in 0..raw.scene().primitives[primitive.index()].positions.len() {
                    let a = raw.deform_point(id, primitive, point, &raw_world).unwrap();
                    let b = normalized
                        .deform_point(id, primitive, point, &normalized_world)
                        .unwrap();
                    let distance = a
                        .iter()
                        .zip(b)
                        .map(|(x, y)| (x - y).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    max_delta = max_delta.max(distance);
                    points += 1;
                }
            }
        }
        assert_eq!(points, row["vertices"].as_u64().unwrap() as usize);
        let expected = row["restWorldVertexDelta"].as_f64().unwrap();
        eprintln!("{rig}: {points} positions matrix delta {matrix_delta:.12e}; native rest LBS delta {max_delta:.12e}; Three {expected:.12e}");
        // Both independently execute CPU LBS; source float skin weight handling
        // differs slightly, while the perturbation must agree to sub-nm scale.
        assert!(
            (max_delta - expected).abs() < 1e-9,
            "{rig}: native vs Three delta mismatch"
        );
        total.0 += 1;
        total.1 += points;
    }
    assert_eq!(total, (9, 22491));
}
