use m2m_skin_core::{
    smooth_bone_weight_boundaries, AdjacencyBudget, SkinVertex, SmootherBone, SmootherBoundaryKind,
    SmootherBoundaryPair, SmootherBudget, SmootherError, Triangles,
};
fn f64_bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn rows(raw: &str) -> Vec<SkinVertex> {
    raw.split(';')
        .filter(|s| !s.is_empty())
        .map(|r| {
            let v: Vec<_> = r.split(',').collect();
            SkinVertex {
                joints: std::array::from_fn(|i| v[i].parse::<i64>().unwrap() as u32),
                weights: std::array::from_fn(|i| f64_bits(v[i + 4])),
            }
        })
        .collect()
}
fn name(raw: &str) -> String {
    String::from_utf8(
        raw.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect(),
    )
    .unwrap()
}
fn pairs(raw: &str) -> Vec<SmootherBoundaryPair> {
    raw.split(';')
        .filter(|s| !s.is_empty())
        .map(|r| {
            let v: Vec<_> = r.split(',').collect();
            let kind = match v[4] {
                "torso" => SmootherBoundaryKind::Torso,
                "limb" => SmootherBoundaryKind::Limb,
                "extremity" => SmootherBoundaryKind::Extremity,
                "standard" => SmootherBoundaryKind::Standard,
                _ => panic!("unknown fixture kind"),
            };
            SmootherBoundaryPair {
                vertex_a: v[0].parse().unwrap(),
                vertex_b: v[1].parse().unwrap(),
                bone_a: v[2].parse().unwrap(),
                bone_b: v[3].parse().unwrap(),
                kind,
            }
        })
        .collect()
}
#[test]
fn actual_three_ordered_pairs_and_detached_weights() {
    let mut cases = 0;
    for line in include_str!("fixtures/smoother-kernel-oracle.tsv").lines() {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f.len(), 9);
        let b: Vec<_> = f[1]
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|r| {
                let v: Vec<_> = r.split(',').collect();
                (
                    name(v[0]),
                    if v[1] == "-" {
                        None
                    } else {
                        Some(v[1].parse().unwrap())
                    },
                    v[2] == "1",
                )
            })
            .collect();
        let bones: Vec<_> = b
            .iter()
            .map(|(name, parent, has_bone_parent)| SmootherBone {
                name,
                parent: *parent,
                has_bone_parent: *has_bone_parent,
            })
            .collect();
        let positions: Vec<_> = f[2]
            .split(',')
            .filter(|s| !s.is_empty())
            .map(f64_bits)
            .collect();
        let positions = positions.as_chunks::<3>().0.to_vec();
        let indices: Vec<u32> = f[3]
            .split(',')
            .filter(|s| !s.is_empty() && *s != "none")
            .map(|s| s.parse().unwrap())
            .collect();
        let triangles = if f[3] == "none" {
            Triangles::NonIndexed
        } else {
            Triangles::Indexed(&indices)
        };
        let rows_before = rows(f[4]);
        let budget = SmootherBudget {
            adjacency: AdjacencyBudget {
                max_vertices: 4096,
                max_triangles: 4096,
                max_directed_edges: 24576,
            },
            max_operations: f[5].parse().unwrap(),
        };
        let result =
            smooth_bone_weight_boundaries(&positions, triangles, &bones, &rows_before, budget);
        if f[6] != "-" {
            let error = result.unwrap_err();
            use SmootherError::*;
            assert!(
                match f[6] {
                    "InvalidJoint" => matches!(error, InvalidJoint { .. }),
                    "InvalidWeight" => matches!(error, InvalidWeight { .. }),
                    "NoInfluence" => matches!(error, NoInfluence { .. }),
                    "Shape" => error == Shape,
                    "Grouping" => matches!(error, Grouping(_)),
                    "Adjacency" => matches!(error, Adjacency(_)),
                    "ParentTopology" => error == ParentTopology,
                    "OperationBudget" => error == OperationBudget,
                    _ => false,
                },
                "{}:{error:?}",
                f[0]
            );
        } else {
            let actual = result.unwrap();
            assert_eq!(actual.pairs, pairs(f[7]), "{}: pair order", f[0]);
            let expected = rows(f[8]);
            assert_eq!(actual.rows.len(), expected.len(), "{}", f[0]);
            for (i, (a, b)) in actual.rows.iter().zip(&expected).enumerate() {
                assert_eq!(a.joints, b.joints, "{} row {i}", f[0]);
                assert_eq!(
                    a.weights.map(f64::to_bits),
                    b.weights.map(f64::to_bits),
                    "{} row {i}",
                    f[0]
                );
            }
        }
        let original = rows(f[4]);
        for (a, b) in rows_before.iter().zip(&original) {
            assert_eq!(a.joints, b.joints);
            assert_eq!(a.weights.map(f64::to_bits), b.weights.map(f64::to_bits));
        }
        cases += 1;
    }
    assert_eq!(cases, 105);
}
