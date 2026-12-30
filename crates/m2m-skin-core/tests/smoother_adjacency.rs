use m2m_skin_core::{
    smoother_vertex_adjacency, vertex_adjacency, AdjacencyBudget, AdjacencyError, Triangles,
};

fn budget(vertices: usize, triangles: usize, directed: usize) -> AdjacencyBudget {
    AdjacencyBudget {
        max_vertices: vertices,
        max_triangles: triangles,
        max_directed_edges: directed,
    }
}
#[test]
fn actual_ordered_smoother_adjacency_oracle() {
    // TSV generator derives this exact fixture from the real TS JSON oracle.
    // Avoid adding a serde dependency to this standalone pure skin crate.
    let mut fixtures = 0;
    for line in include_str!("fixtures/smoother-adjacency-oracle.tsv").lines() {
        let columns: Vec<_> = line.split('\t').collect();
        assert_eq!(columns.len(), 8);
        let name = columns[0];
        let count: usize = columns[1].parse().unwrap();
        let indices: Vec<u32> = if columns[2] == "-" || columns[2].is_empty() {
            Vec::new()
        } else {
            columns[2].split(',').map(|x| x.parse().unwrap()).collect()
        };
        let triangles = if columns[2] == "-" {
            Triangles::NonIndexed
        } else {
            Triangles::Indexed(&indices)
        };
        let got = smoother_vertex_adjacency(
            count,
            triangles,
            budget(
                columns[3].parse().unwrap(),
                columns[4].parse().unwrap(),
                columns[5].parse().unwrap(),
            ),
        );
        if columns[6] == "ok" {
            let expected: Vec<Vec<u32>> = if count == 0 {
                Vec::new()
            } else {
                columns[7]
                    .split(';')
                    .map(|row| {
                        if row.is_empty() {
                            Vec::new()
                        } else {
                            row.split(',').map(|x| x.parse().unwrap()).collect()
                        }
                    })
                    .collect()
            };
            assert_eq!(got.unwrap(), expected, "{name}");
        } else {
            let expected = match columns[6] {
                "VertexBudget" => AdjacencyError::VertexBudget,
                "TriangleBudget" => AdjacencyError::TriangleBudget,
                "EdgeBudget" => AdjacencyError::EdgeBudget,
                "IncompleteTriangle" => AdjacencyError::IncompleteTriangle {
                    index_count: indices.len(),
                },
                "IndexOutOfRange" => {
                    let (corner, index) = indices
                        .iter()
                        .copied()
                        .enumerate()
                        .find(|(_, i)| *i as usize >= count)
                        .unwrap();
                    AdjacencyError::IndexOutOfRange { corner, index }
                }
                _ => panic!("unknown fixture error"),
            };
            assert_eq!(got, Err(expected), "{name}");
        }
        fixtures += 1;
    }
    assert_eq!(fixtures, 75);
}
#[test]
fn private_smoother_is_not_shared_paint_adjacency() {
    let b = budget(4, 4, 24);
    let face = [0, 1, 2];
    let smoother = smoother_vertex_adjacency(3, Triangles::Indexed(&face), b).unwrap();
    let paint = vertex_adjacency(3, Triangles::Indexed(&face), b).unwrap();
    assert_ne!(smoother, paint);
    assert_eq!(smoother[2], vec![0, 1]);
    assert_eq!(paint[2], vec![1, 0]);
    assert_eq!(
        smoother_vertex_adjacency(3, Triangles::NonIndexed, b).unwrap(),
        vec![vec![], vec![], vec![]]
    );
    assert_eq!(
        smoother_vertex_adjacency(1, Triangles::Indexed(&[0, 0, 0]), b).unwrap(),
        vec![vec![0]]
    );
    assert_eq!(
        vertex_adjacency(1, Triangles::Indexed(&[0, 0, 0]), b).unwrap(),
        vec![vec![]]
    );
}
