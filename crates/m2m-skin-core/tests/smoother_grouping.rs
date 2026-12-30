use m2m_skin_core::{smoother_position_groups, SmootherGroupingError::*};

#[test]
fn actual_three_position_map_and_shared_lookup() {
    let parse_groups = |field: &str| -> Vec<Vec<u32>> {
        if field.is_empty() {
            return vec![];
        }
        field
            .split(';')
            .map(|r| r.split(',').map(|v| v.parse().unwrap()).collect())
            .collect()
    };
    let mut cases = 0;
    for line in include_str!("fixtures/smoother-grouping-oracle.tsv").lines() {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f.len(), 7);
        let positions: Vec<_> = f[3]
            .split(',')
            .filter(|v| !v.is_empty())
            .map(|v| f64::from_bits(u64::from_str_radix(v, 16).unwrap()))
            .collect();
        let positions: Vec<_> = positions.as_chunks::<3>().0.to_vec();
        let result =
            smoother_position_groups(&positions, f[1].parse().unwrap(), f[2].parse().unwrap());
        if f[4] != "-" {
            let error = result.unwrap_err();
            assert!(
                match f[4] {
                    "Shape" => error == Shape,
                    "VertexBudget" => error == VertexBudget,
                    "UnsupportedCoordinate" => matches!(error, UnsupportedCoordinate { .. }),
                    _ => false,
                },
                "{}: {error:?}",
                f[0]
            );
        } else {
            let actual = result.unwrap();
            assert_eq!(actual.groups(), parse_groups(f[5]), "{}", f[0]);
            let shared: Vec<_> = (0..positions.len())
                .map(|i| actual.shared_vertices(i).unwrap().to_vec())
                .collect();
            assert_eq!(shared, parse_groups(f[6]), "{}", f[0]);
            assert_eq!(actual.shared_vertices(positions.len()), None);
        }
        cases += 1;
    }
    assert_eq!(cases, 80);
}
