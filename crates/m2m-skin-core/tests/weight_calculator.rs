use m2m_skin_core::weight_calculator::{
    calculate_median_weights, calculate_median_weights_flat, MedianBone, MedianError, MedianRig,
};
fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn decode(s: &str) -> String {
    String::from_utf8(
        s.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
            .collect(),
    )
    .unwrap()
}
fn rig(s: &str) -> MedianRig {
    use MedianRig::*;
    match s {
        "human" => Human,
        "fox" => Fox,
        "bird" => Bird,
        "dragon" => Dragon,
        "kaiju" => Kaiju,
        "spider" => Spider,
        "snake" => Snake,
        "fish" => Fish,
        "horse" => Horse,
        _ => panic!("fixture rig"),
    }
}
#[test]
fn actual_three_median_assignment_exact_slots_and_sparse_segmentation() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/weight-calculator-oracle.tsv"),
    )
    .expect("generate actual Three fixture first");
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap().split('\t').collect::<Vec<_>>(),
        [
            "V",
            "1",
            "187",
            "fd37668ea5a106ed0115b6fcd12c0ce7e7be0443414f0d9bf53e137beb174d13",
            "14e9a03c53ed1a658a69f4e7a7aba86d06c62818d11666015f1ec571dba94d49",
            "668c5bb0ae7da8c3c6ce534714001a270bf3e63a3338a6cb561d894edc123b6f"
        ]
    );
    let (mut parity_rows, mut groups, mut corrected, mut refused) = (0, 0, 0, 0);
    while let Some(line) = lines.next() {
        let c: Vec<_> = line.split('\t').collect();
        assert_eq!(c[0], "G");
        let name = c[1];
        let r = rig(c[2]);
        let policy = c[3];
        let tracking = bits(c[4]);
        let n: usize = c[5].parse().unwrap();
        let m: usize = c[6].parse().unwrap();
        let raw: Vec<Vec<_>> = (0..n)
            .map(|_| lines.next().unwrap().split('\t').collect())
            .collect();
        let names: Vec<_> = raw.iter().map(|b| decode(b[1])).collect();
        let bones: Vec<_> = raw
            .iter()
            .zip(&names)
            .map(|(b, name)| {
                assert_eq!(b[0], "B");
                MedianBone {
                    name,
                    parent: if b[2] == "-" {
                        None
                    } else {
                        Some(b[2].parse().unwrap())
                    },
                    child_count: b[3].parse().unwrap(),
                    excluded: b[4] == "1",
                    median: std::array::from_fn(|i| bits(b[5 + i])),
                }
            })
            .collect();
        let mut positions = Vec::new();
        let mut expected_j = Vec::new();
        let mut expected_w = Vec::new();
        for _ in 0..m {
            let x: Vec<_> = lines.next().unwrap().split('\t').collect();
            assert_eq!(x[0], "R");
            positions.push(std::array::from_fn(|i| bits(x[1 + i])));
            expected_j.push(std::array::from_fn::<u32, 4, _>(|i| {
                x[4 + i].parse().unwrap()
            }));
            expected_w.push(std::array::from_fn::<u64, 4, _>(|i| {
                bits(x[8 + i]).to_bits()
            }));
        }
        let s = lines.next().unwrap().strip_prefix("S\t").unwrap();
        let expected_seg: Vec<Option<Vec<usize>>> = if s.is_empty() {
            vec![]
        } else {
            s.split(';')
                .map(|v| {
                    if v == "-" {
                        None
                    } else {
                        Some(v.split(',').map(|x| x.parse().unwrap()).collect())
                    }
                })
                .collect()
        };
        assert_eq!(lines.next(), Some("E"));
        groups += 1;
        let actual = calculate_median_weights(&bones, &positions, r, tracking);
        match policy {
            "parity" => {
                let actual = actual.unwrap();
                assert_eq!(actual.segmentation, expected_seg, "{name}");
                assert_eq!(actual.rows.len(), m);
                for (i, row) in actual.rows.iter().enumerate() {
                    assert_eq!(row.joints, expected_j[i], "{name}:{i}");
                    assert_eq!(row.weights.map(f64::to_bits), expected_w[i], "{name}:{i}");
                }
                let flat: Vec<_> = positions.iter().flatten().copied().collect();
                assert_eq!(
                    calculate_median_weights_flat(&bones, &flat, r, tracking).unwrap(),
                    actual
                );
                parity_rows += m;
            }
            "cutoff" => {
                assert_eq!(expected_j, vec![[0, 0, 0, 0]]);
                let expected = if name == "exact-cutoff-1000" { 1 } else { 2 };
                let actual = actual.unwrap();
                assert_eq!(actual.rows[0].joints, [expected, 0, 0, 0]);
                assert_eq!(actual.segmentation[expected as usize], Some(vec![0]));
                corrected += 1;
            }
            "no-eligible" => {
                assert_eq!(expected_j, vec![[0, 0, 0, 0]]);
                assert_eq!(actual, Err(MedianError::NoEligibleBone { vertex: 0 }));
                refused += 1;
            }
            _ => panic!("fixture policy"),
        }
    }
    assert_eq!((groups, parity_rows, corrected, refused), (17, 35, 2, 2));
}
fn b(
    name: &str,
    parent: Option<usize>,
    child_count: usize,
    excluded: bool,
    median: [f64; 3],
) -> MedianBone<'_> {
    MedianBone {
        name,
        parent,
        child_count,
        excluded,
        median,
    }
}
#[test]
fn malformed_graph_inputs_and_overflow_refuse_transactionally() {
    use MedianError::*;
    let mut bones = [
        b("root", None, 1, true, [0.; 3]),
        b("hips", Some(0), 0, false, [1., 0., 0.]),
    ];
    let p = [[0.; 3], [1.; 3]];
    let calc =
        |b: &[MedianBone<'_>], p: &[[f64; 3]], d| calculate_median_weights(b, p, MedianRig::Fox, d);
    assert_eq!(calc(&[], &p, 0.), Err(JointCount));
    bones[1].parent = Some(2);
    assert_eq!(calc(&bones, &p, 0.), Err(InvalidParent { joint: 1 }));
    bones[1].parent = Some(0);
    bones[0].child_count = 0;
    assert_eq!(calc(&bones, &p, 0.), Err(InvalidTopology { joint: 0 }));
    bones[0].child_count = 1;
    bones[0].parent = Some(1);
    bones[1].child_count = 1;
    assert!(matches!(calc(&bones, &p, 0.), Err(InvalidTopology { .. })));
    bones[0].parent = None;
    bones[1].child_count = 0;
    bones[0].excluded = false;
    assert_eq!(calc(&bones, &p, 0.), Err(InvalidExclusion { joint: 0 }));
    bones[0].excluded = true;
    bones[1].median[0] = f64::NAN;
    assert_eq!(calc(&bones, &p, 0.), Err(InvalidMedian { joint: 1 }));
    bones[1].median[0] = 1.;
    assert_eq!(
        calc(&bones, &[[0.; 3], [f64::NAN, 0., 0.]], 0.),
        Err(InvalidPosition { vertex: 1 })
    );
    assert_eq!(calc(&bones, &p, -1.), Err(InvalidTrackingDistance));
    assert_eq!(
        calc(&bones, &p, f64::INFINITY),
        Err(InvalidTrackingDistance)
    );
    assert_eq!(
        calculate_median_weights_flat(&bones, &[0., 1.], MedianRig::Fox, 0.),
        Err(PositionShape)
    );
    assert_eq!(
        calc(&bones, &[[0.; 3], [f64::MAX, 0., 0.]], 0.),
        Err(NonFiniteDistance {
            vertex: 1,
            joint: 1
        })
    );
    assert_eq!(calc(&bones, &[], 0.).unwrap().segmentation, vec![]);
}
