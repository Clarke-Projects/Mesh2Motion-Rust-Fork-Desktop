use m2m_skin_core::{
    bone_midpoint::{
        median_inputs, observed_bone_midpoints, tracking_distance, tracking_origin, MidpointError,
        TrackingRayError, WorldBone,
    },
    weight_calculator::{calculate_median_weights, MedianRig},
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
fn index(s: &str) -> Option<usize> {
    if s == "-" {
        None
    } else {
        Some(s.parse().unwrap())
    }
}
#[test]
fn actual_three_world_matrix_child_order_and_midpoint_exact() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/bone-midpoint-oracle.tsv"),
    )
    .expect("generate actual Three fixture first");
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap().split('\t').collect::<Vec<_>>(),
        [
            "V",
            "1",
            "187",
            "14e9a03c53ed1a658a69f4e7a7aba86d06c62818d11666015f1ec571dba94d49",
            "ecb0f310d3ce795b802937552356fa421c2b8d0b01386d7a7f25b5f2da1bd2ce"
        ]
    );
    let (mut groups, mut count) = (0, 0);
    while let Some(line) = lines.next() {
        let cols: Vec<_> = line.split('\t').collect();
        assert_eq!(cols[0], "G");
        let name = cols[1];
        let n: usize = cols[2].parse().unwrap();
        let rows: Vec<Vec<_>> = (0..n)
            .map(|_| lines.next().unwrap().split('\t').collect())
            .collect();
        assert_eq!(lines.next(), Some("E"));
        let names: Vec<_> = rows.iter().map(|b| decode(b[1])).collect();
        let children: Vec<Vec<usize>> = rows
            .iter()
            .map(|b| {
                if b[5] == "-" {
                    vec![]
                } else {
                    b[5].split(',').map(|x| x.parse().unwrap()).collect()
                }
            })
            .collect();
        let input: Vec<_> = rows
            .iter()
            .zip(&names)
            .zip(&children)
            .map(|((b, name), children)| {
                assert_eq!(b.len(), 30);
                WorldBone {
                    name,
                    matrix_world: std::array::from_fn(|i| bits(b[6 + i])),
                    parent_joint: index(b[2]),
                    has_bone_parent: b[3] == "1",
                    child_count: b[4].parse().unwrap(),
                    bone_children: children,
                }
            })
            .collect();
        let (actual, median) = median_inputs(&input).unwrap();
        for (i, (a, b)) in actual.iter().zip(rows).enumerate() {
            assert_eq!(
                a.world_position.map(f64::to_bits),
                std::array::from_fn(|i| bits(b[22 + i]).to_bits()),
                "{name}:{i} world"
            );
            assert_eq!(a.primary_child, index(b[25]), "{name}:{i} child");
            assert_eq!(
                a.median.map(f64::to_bits),
                std::array::from_fn(|i| bits(b[26 + i]).to_bits()),
                "{name}:{i} median"
            );
            assert_eq!(a.excluded, b[29] == "1");
            assert_eq!(
                median[i].median.map(f64::to_bits),
                a.median.map(f64::to_bits)
            );
            assert_eq!(median[i].excluded, a.excluded);
        }
        assert_eq!(
            calculate_median_weights(&median, &[], MedianRig::Fox, 0.)
                .unwrap()
                .rows
                .len(),
            0
        );
        groups += 1;
        count += n;
    }
    assert_eq!((groups, count), (6, 30));
}
fn matrix(x: f64) -> [f64; 16] {
    [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, 0., 0., 1.,
    ]
}
#[test]
fn graph_and_matrix_failures_and_tracking_qualification() {
    let mut b = [
        WorldBone {
            name: "root",
            matrix_world: matrix(0.),
            parent_joint: None,
            has_bone_parent: false,
            bone_children: &[1],
            child_count: 1,
        },
        WorldBone {
            name: "pelvis",
            matrix_world: matrix(2.),
            parent_joint: Some(0),
            has_bone_parent: true,
            bone_children: &[],
            child_count: 0,
        },
    ];
    let (_, m) = median_inputs(&b).unwrap();
    assert_eq!(tracking_origin(&m, "PELVIS"), Ok((1, [2., 0., 0.])));
    assert_eq!(
        tracking_origin(&m, "missing"),
        Err(TrackingRayError::TrackingBoneMissing)
    );
    assert_eq!(
        tracking_origin(&m, ""),
        Err(TrackingRayError::InvalidTrackingName)
    );
    assert_eq!(tracking_distance([2., 3., 1.], Some([2., 1., 1.])), Ok(2.2));
    assert_eq!(tracking_distance([2., 3., 1.], None), Ok(0.));
    assert_eq!(
        tracking_distance([f64::NAN, 0., 0.], None),
        Err(TrackingRayError::NonFiniteOrigin)
    );
    assert_eq!(
        tracking_distance([0.; 3], Some([f64::INFINITY, 0., 0.])),
        Err(TrackingRayError::NonFiniteHit)
    );
    assert_eq!(
        tracking_distance([f64::MAX, 0., 0.], Some([-f64::MAX, 0., 0.])),
        Err(TrackingRayError::NonFiniteDistance)
    );
    drop(m);
    b[0].matrix_world[3] = 0.1;
    assert_eq!(
        observed_bone_midpoints(&b),
        Err(MidpointError::InvalidWorldMatrix { joint: 0 })
    );
    b[0].matrix_world[3] = 0.;
    b[1].matrix_world[12] = f64::NAN;
    assert_eq!(
        observed_bone_midpoints(&b),
        Err(MidpointError::InvalidWorldMatrix { joint: 1 })
    );
    b[1].matrix_world[12] = 2.;
    b[0].bone_children = &[1, 1];
    b[0].child_count = 2;
    assert!(matches!(
        observed_bone_midpoints(&b),
        Err(MidpointError::Hierarchy(_))
    ));
    b[0].bone_children = &[1];
    b[0].child_count = 1;
    b[0].matrix_world[12] = -f64::MAX;
    b[1].matrix_world[12] = f64::MAX;
    assert_eq!(
        observed_bone_midpoints(&b),
        Err(MidpointError::NonFiniteMedian { joint: 0 })
    );
}
