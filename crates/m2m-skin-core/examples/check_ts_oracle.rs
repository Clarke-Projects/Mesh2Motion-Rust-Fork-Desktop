//! Read the independent production-TS oracle's TSV, not a second GLB loader.
use m2m_skin_core::{
    normalize_weights, vertex_adjacency, AdjacencyBudget, NormalizePolicy, SkinVertex, Triangles,
};
use std::{env, fs};
fn main() {
    let input = fs::read_to_string(env::args_os().nth(1).expect("corpus.tsv")).unwrap();
    let mut lines = input.lines().peekable();
    let mut total = (0usize, 0usize, 0usize, 0usize);
    while let Some(header) = lines.next() {
        let h: Vec<_> = header.split('\t').collect();
        assert_eq!(h[0], "G");
        let n: usize = h[4].parse().unwrap();
        let joints: usize = h[5].parse().unwrap();
        let triangles: usize = h[6].parse().unwrap();
        let mut rows = Vec::with_capacity(n);
        let mut expected = Vec::with_capacity(n);
        for _ in 0..n {
            let w: Vec<_> = lines.next().unwrap().split('\t').collect();
            assert_eq!(w[0], "W");
            assert_eq!(w.len(), 13);
            rows.push(SkinVertex {
                joints: std::array::from_fn(|i| w[1 + i].parse().unwrap()),
                weights: std::array::from_fn(|i| w[5 + i].parse().unwrap()),
            });
            expected.push(std::array::from_fn(|i| w[9 + i].parse::<f64>().unwrap()));
        }
        let mut indices = Vec::with_capacity(triangles * 3);
        for _ in 0..triangles {
            let t: Vec<_> = lines.next().unwrap().split('\t').collect();
            assert_eq!(t[0], "T");
            indices.extend(t[1..].iter().map(|v| v.parse::<u32>().unwrap()));
        }
        let expected_adj: Vec<Vec<u32>> = (0..n)
            .map(|_| {
                let a: Vec<_> = lines.next().unwrap().split('\t').collect();
                assert_eq!(a[0], "A");
                a[1..].iter().map(|v| v.parse().unwrap()).collect()
            })
            .collect();
        for mode in [NormalizePolicy::AutoSkin, NormalizePolicy::Paint] {
            let out = normalize_weights(&rows, joints, mode).unwrap();
            for ((row, source), exp) in out.iter().zip(&rows).zip(&expected) {
                assert_eq!(row.joints, source.joints);
                assert_eq!(row.weights.map(f64::to_bits), exp.map(f64::to_bits));
            }
        }
        let adj = vertex_adjacency(
            n,
            Triangles::Indexed(&indices),
            AdjacencyBudget {
                max_vertices: n,
                max_triangles: triangles,
                max_directed_edges: triangles * 6,
            },
        )
        .unwrap();
        assert_eq!(adj, expected_adj);
        let edges = adj.iter().map(Vec::len).sum::<usize>();
        println!("{} mesh{} primitive{}: {} rows (both policies), {} triangles, {} ordered adjacency links EXACT",h[1],h[2],h[3],n,triangles,edges);
        total.0 += 1;
        total.1 += n;
        total.2 += triangles;
        total.3 += edges;
    }
    println!(
        "TOTAL {} primitives, {} weight rows, {} triangles, {} adjacency links EXACT",
        total.0, total.1, total.2, total.3
    );
}
