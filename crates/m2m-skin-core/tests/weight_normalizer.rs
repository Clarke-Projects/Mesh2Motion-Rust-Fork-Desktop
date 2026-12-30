use m2m_skin_core::{
    find_solver_vertices_with_incorrect_weight_sum, normalize_solver_flat_weights,
    FlatJointValidation, FlatSkinWeightError,
};

fn bits_list(input: &str) -> Vec<f64> {
    if input.is_empty() || input == "-" {
        Vec::new()
    } else {
        input
            .split(',')
            .map(|s| f64::from_bits(u64::from_str_radix(s, 16).unwrap()))
            .collect()
    }
}
fn number(input: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(input, 16).unwrap())
}
fn all_bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn actual_solver_public_weight_normalizer_oracle() {
    let mut fixtures = 0;
    for line in include_str!("fixtures/weight-normalizer-oracle.tsv").lines() {
        let c: Vec<_> = line.split('\t').collect();
        assert_eq!(c.len(), 12);
        let name = c[0];
        let count = (c[1] != "-").then(|| number(c[1]));
        let original = bits_list(c[2]);
        let indices = bits_list(c[4]);
        let joint_count = (c[3] != "-").then(|| number(c[3]));
        let joints = joint_count.map(|count| FlatJointValidation {
            indices: &indices,
            count,
        });
        let before_joints = all_bits(&indices);
        let before = all_bits(&original);
        let report = find_solver_vertices_with_incorrect_weight_sum(count, &original, joints);
        let mut normalized = original.clone();
        let result = normalize_solver_flat_weights(count, &mut normalized, joints);
        if c[5] == "ok" {
            let expected: Vec<usize> = if c[10].is_empty() {
                Vec::new()
            } else {
                c[10].split(',').map(|s| s.parse().unwrap()).collect()
            };
            assert_eq!(report.unwrap(), expected, "{name}");
            assert_eq!(result, Ok(()), "{name}");
        } else {
            let vertex = || c[6].parse::<usize>().unwrap();
            let slot = || c[7].parse::<usize>().unwrap();
            let expected_len = || c[8].parse::<u64>().unwrap();
            let actual_len = || c[9].parse::<usize>().unwrap();
            let expected = match c[5] {
                "INVALID_VERTEX_COUNT" => FlatSkinWeightError::InvalidVertexCount,
                "INVALID_WEIGHT_LENGTH" => FlatSkinWeightError::InvalidWeightLength {
                    expected: expected_len(),
                    actual: actual_len(),
                },
                "INVALID_JOINT_COUNT" => FlatSkinWeightError::InvalidJointCount {
                    count_bits: joint_count.unwrap().to_bits(),
                },
                "INVALID_JOINT_LENGTH" => FlatSkinWeightError::InvalidJointLength {
                    expected: expected_len(),
                    actual: actual_len(),
                },
                "JOINT_OUT_OF_RANGE" => FlatSkinWeightError::JointOutOfRange {
                    vertex: vertex(),
                    slot: slot(),
                    joint_bits: indices[vertex() * 4 + slot()].to_bits(),
                },
                "NON_FINITE_WEIGHT" => FlatSkinWeightError::NonFiniteWeight {
                    vertex: vertex(),
                    slot: slot(),
                },
                "WEIGHT_OUT_OF_RANGE" => FlatSkinWeightError::WeightOutOfRange {
                    vertex: vertex(),
                    slot: slot(),
                    weight_bits: original[vertex() * 4 + slot()].to_bits(),
                },
                "NO_INFLUENCE" => FlatSkinWeightError::NoInfluence { vertex: vertex() },
                _ => panic!("unknown fixture code: {name}"),
            };
            assert_eq!(report, Err(expected.clone()), "{name}");
            assert_eq!(result, Err(expected), "{name}");
            assert_eq!(
                all_bits(&normalized),
                before,
                "{name}: mutation after refusal"
            );
        }
        assert_eq!(all_bits(&original), before, "{name}: input report mutation");
        assert_eq!(all_bits(&indices), before_joints, "{name}: joint mutation");
        assert_eq!(
            all_bits(&normalized),
            all_bits(&bits_list(c[11])),
            "{name}: exact output bits"
        );
        fixtures += 1;
    }
    assert_eq!(fixtures, 160);
}

#[test]
fn existing_paint_auto_policy_and_solver_adapter_remain_distinct() {
    use m2m_skin_core::{normalize_weights, NormalizePolicy, SkinVertex};
    let row = SkinVertex {
        joints: [0, 0, 0, 0],
        weights: [0.5, 0.49995, 0., -0.],
    };
    let auto = normalize_weights(&[row], 1, NormalizePolicy::AutoSkin).unwrap()[0];
    let paint = normalize_weights(&[row], 1, NormalizePolicy::Paint).unwrap()[0];
    let mut solver = row.weights;
    normalize_solver_flat_weights(Some(1.), &mut solver, None).unwrap();
    assert_eq!(all_bits(&solver), all_bits(&auto.weights));
    assert_ne!(all_bits(&solver), all_bits(&paint.weights));
}
