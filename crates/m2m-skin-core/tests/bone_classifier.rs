use m2m_skin_core::bone_classifier::{BoneCategory, BoneClassificationInput, BoneClassifier};

#[test]
fn actual_three_bone_classification_and_every_boundary() {
    let mut lines = include_str!("fixtures/bone-classifier-oracle.tsv").lines();
    let header: Vec<_> = lines.next().unwrap().split('\t').collect();
    assert_eq!(&header[..3], &["V", "1", "187"]);
    assert_eq!(header.len(), 5);
    let mut rigs = 0;
    let mut total = 0;
    let mut pairs = 0;
    while let Some(group) = lines.next() {
        let fields: Vec<_> = group.split('\t').collect();
        assert_eq!(fields[0], "G");
        let n: usize = fields[2].parse().unwrap();
        let mut inputs = Vec::new();
        let mut expected = Vec::new();
        for _ in 0..n {
            let row: Vec<_> = lines.next().unwrap().split('\t').collect();
            assert_eq!(row[0], "B");
            inputs.push(BoneClassificationInput {
                name: row[1],
                has_bone_parent: row[2] == "1",
            });
            expected.push(match row[3] {
                "torso" => BoneCategory::Torso,
                "limb" => BoneCategory::Limb,
                "extremity" => BoneCategory::Extremity,
                "root" => BoneCategory::Root,
                "other" => BoneCategory::Other,
                _ => panic!("unknown source category"),
            });
        }
        let classifier = BoneClassifier::new(&inputs);
        for (i, category) in expected.into_iter().enumerate() {
            assert_eq!(classifier.category(i), category, "{} bone {i}", fields[1]);
        }
        assert_eq!(classifier.category(n), BoneCategory::Other);
        for i in 0..=n {
            let row = lines.next().unwrap().strip_prefix("P\t").unwrap();
            assert_eq!(row.len(), n + 1);
            for (j, e) in row.bytes().enumerate() {
                let a = u8::from(classifier.is_limb_boundary(i, j))
                    | (u8::from(classifier.is_extremity_boundary(i, j)) << 1)
                    | (u8::from(classifier.is_torso_boundary(i, j)) << 2);
                assert_eq!(a, e - b'0', "{} pair {i}/{j}", fields[1]);
                pairs += 1;
            }
        }
        rigs += 1;
        total += n;
    }
    assert_eq!(rigs, 11);
    assert_eq!(total, 532);
    assert!(pairs > 28_000);
    println!("{rigs} groups {total} bones {pairs} ordered boundary pairs EXACT");
}
