use m2m_skin_core::{
    build_extremity_axes, correct_extremity_weights_flat, ExtremityAxis, ExtremityBoneSnapshot,
    ExtremityCorrectionError,
};

fn bits_list(input: &str) -> Vec<f64> {
    if input.is_empty() {
        Vec::new()
    } else {
        input
            .split(',')
            .map(|s| f64::from_bits(u64::from_str_radix(s, 16).unwrap()))
            .collect()
    }
}
fn ints<T: std::str::FromStr>(input: &str) -> Vec<T>
where
    T::Err: std::fmt::Debug,
{
    if input.is_empty() {
        Vec::new()
    } else {
        input.split(',').map(|s| s.parse().unwrap()).collect()
    }
}
fn optional<T: std::str::FromStr>(input: &str) -> Option<T>
where
    T::Err: std::fmt::Debug,
{
    (input != "-").then(|| input.parse().unwrap())
}
fn name(input: &str) -> String {
    let bytes = input
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    String::from_utf8(bytes).unwrap()
}
fn bone(input: &str) -> ExtremityBoneSnapshot {
    let f: Vec<_> = input.split('|').collect();
    assert_eq!(f.len(), 6);
    ExtremityBoneSnapshot {
        name: name(f[0]),
        world_position: bits_list(f[1]).try_into().unwrap(),
        parent_joint: optional(f[2]),
        has_bone_parent: f[3] == "1",
        bone_children: ints(f[4]),
        child_count: f[5].parse().unwrap(),
    }
}
fn axis(input: &str) -> ExtremityAxis {
    let f: Vec<_> = input.split('|').collect();
    assert_eq!(f.len(), 5);
    ExtremityAxis {
        joint: f[0].parse().unwrap(),
        parent_joint: f[1].parse().unwrap(),
        primary_child: optional(f[2]),
        head: bits_list(f[3]).try_into().unwrap(),
        direction: bits_list(f[4]).try_into().unwrap(),
    }
}
fn error_code(error: &ExtremityCorrectionError) -> &'static str {
    use ExtremityCorrectionError::*;
    match error {
        JointCount => "JointCount",
        InvalidParent { .. } => "InvalidParent",
        InvalidChild { .. } => "InvalidChild",
        InvalidTopology => "InvalidTopology",
        NonFiniteBonePosition { .. } => "NonFiniteBonePosition",
        InvalidAxis { .. } => "InvalidAxis",
        PositionShape => "PositionShape",
        SkinShape => "SkinShape",
        RowCount => "RowCount",
        NonFinitePosition { .. } => "NonFinitePosition",
        JointOutOfRange { .. } => "JointOutOfRange",
        NonFiniteWeight { .. } => "NonFiniteWeight",
        WeightOutOfRange { .. } => "WeightOutOfRange",
        NoInfluence { .. } => "NoInfluence",
        NonFiniteProjection { .. } => "NonFiniteProjection",
        Allocation => "Allocation",
    }
}

#[test]
fn actual_extremity_axes_and_parent_side_correction_oracle() {
    let mut fixtures = 0;
    for line in include_str!("fixtures/extremity-correction-oracle.tsv").lines() {
        let c: Vec<_> = line.split('\t').collect();
        assert_eq!(c.len(), 9);
        let fixture = c[0];
        let bones = c[1].split(';').map(bone).collect::<Vec<_>>();
        let positions = bits_list(c[2]);
        let joints = ints::<u32>(c[3]);
        let weights = bits_list(c[4]);
        let result = correct_extremity_weights_flat(&bones, &positions, &joints, &weights);
        if c[8] == "ok" {
            let result = result.unwrap();
            let expected_axes = if c[5].is_empty() {
                Vec::new()
            } else {
                c[5].split(';').map(axis).collect::<Vec<_>>()
            };
            assert_eq!(result.axes.len(), expected_axes.len(), "{fixture}");
            for (got, expected) in result.axes.iter().zip(&expected_axes) {
                assert_eq!(
                    (got.joint, got.parent_joint, got.primary_child),
                    (
                        expected.joint,
                        expected.parent_joint,
                        expected.primary_child
                    ),
                    "{fixture}"
                );
                assert_eq!(
                    got.head.map(f64::to_bits),
                    expected.head.map(f64::to_bits),
                    "{fixture}"
                );
                assert_eq!(
                    got.direction.map(f64::to_bits),
                    expected.direction.map(f64::to_bits),
                    "{fixture}"
                );
            }
            assert_eq!(
                result
                    .rows
                    .iter()
                    .flat_map(|row| row.joints)
                    .collect::<Vec<_>>(),
                ints::<u32>(c[6]),
                "{fixture}"
            );
            assert_eq!(
                result
                    .rows
                    .iter()
                    .flat_map(|row| row.weights.map(f64::to_bits))
                    .collect::<Vec<_>>(),
                weights.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "{fixture}"
            );
            assert_eq!(
                result.corrected_vertices,
                c[7].parse::<usize>().unwrap(),
                "{fixture}"
            );
        } else {
            assert_eq!(error_code(&result.unwrap_err()), c[8], "{fixture}");
        }
        fixtures += 1;
    }
    assert_eq!(fixtures, 67);
}

#[test]
fn impossible_ordered_hierarchy_refuses_before_decision() {
    use ExtremityCorrectionError::*;
    let b = |name: &str, parent_joint, bone_children: Vec<usize>| ExtremityBoneSnapshot {
        name: name.into(),
        world_position: [0.; 3],
        parent_joint,
        has_bone_parent: parent_joint.is_some(),
        child_count: bone_children.len(),
        bone_children,
    };
    let self_cycle = [b("finger", Some(0), vec![0])];
    assert!(matches!(
        build_extremity_axes(&self_cycle),
        Err(InvalidParent { joint: 0 })
    ));
    let cycle = [b("finger", Some(1), vec![1]), b("tip", Some(0), vec![0])];
    assert_eq!(build_extremity_axes(&cycle), Err(InvalidTopology));
    let out_of_range = [b("finger", None, vec![1])];
    assert!(matches!(
        build_extremity_axes(&out_of_range),
        Err(InvalidChild { joint: 0 })
    ));
    let nonreciprocal = [b("palm", None, vec![]), b("finger", Some(0), vec![])];
    assert!(matches!(
        build_extremity_axes(&nonreciprocal),
        Err(InvalidParent { joint: 1 })
    ));
    let duplicate = [b("palm", None, vec![1, 1]), b("finger", Some(0), vec![])];
    assert!(matches!(
        build_extremity_axes(&duplicate),
        Err(InvalidChild { joint: 0 })
    ));
    assert_eq!(build_extremity_axes(&[]), Err(JointCount));
}
