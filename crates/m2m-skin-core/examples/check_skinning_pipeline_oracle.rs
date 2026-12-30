//! Replays the generated actual Three public pipeline snapshots, no owner
//! scene/asset loader or native algorithm approximation. Large full per-row
//! corpus remains generated outside Git; compact SHA report is checked in.
use m2m_skin_core::{
    calculate_skinning_pipeline, calculate_skinning_pipeline_rows, weight_calculator::MedianRig,
    AdjacencyBudget, ExtremityBoneSnapshot, MedianCacheEntry, SkinVertex, SkinningPipelineError,
    SkinningPipelineInput, SmootherBudget, Triangles,
};
use std::collections::BTreeMap;
fn number(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn hex(s: &str) -> String {
    String::from_utf8(
        s.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect(),
    )
    .unwrap()
}
fn nums<T: std::str::FromStr>(s: &str) -> Vec<T>
where
    T::Err: std::fmt::Debug,
{
    s.split(',')
        .filter(|v| !v.is_empty())
        .map(|v| v.parse().unwrap())
        .collect()
}
fn xyz(s: &[&str]) -> [f64; 3] {
    std::array::from_fn(|i| number(s[i]))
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
        _ => panic!("unknown rig"),
    }
}
fn compare(name: &str, phase: &str, actual: &[SkinVertex], expected: &[SkinVertex]) {
    assert_eq!(actual.len(), expected.len(), "{name}:{phase}");
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(a.joints, b.joints, "{name}:{phase} row{i} joints");
        assert_eq!(
            a.weights.map(f64::to_bits),
            b.weights.map(f64::to_bits),
            "{name}:{phase} row{i} bits"
        );
    }
}
fn main() {
    let input = std::fs::read_to_string(std::env::args_os().nth(1).expect("generated oracle path"))
        .unwrap();
    let mut total_cases = 0;
    let mut accepted = 0;
    let mut total_rows = 0;
    for block in input.split("\nE\n").filter(|s| !s.trim().is_empty()) {
        let mut lines = block.lines();
        let c: Vec<_> = lines.next().unwrap().split('\t').collect();
        assert_eq!(c[0], "C");
        let (name, rig, tracking, plane, error) = (
            c[1],
            rig(c[2]),
            number(c[3]),
            if c[4] == "-" {
                None
            } else {
                Some(number(c[4]))
            },
            c[5],
        );
        let mut bones = Vec::new();
        let mut cache = Vec::new();
        let mut positions = Vec::new();
        let mut indices = None;
        let mut segmentation = Vec::new();
        let mut phases: BTreeMap<&str, Vec<SkinVertex>> = BTreeMap::new();
        let mut leftover = Vec::new();
        for line in lines {
            let f: Vec<_> = line.split('\t').collect();
            match f[0] {
                "B" => {
                    bones.push(ExtremityBoneSnapshot {
                        name: hex(f[1]),
                        parent_joint: if f[2] == "-1" {
                            None
                        } else {
                            Some(f[2].parse().unwrap())
                        },
                        has_bone_parent: f[3] == "1",
                        child_count: f[4].parse().unwrap(),
                        bone_children: nums(f[5]),
                        world_position: xyz(&f[6..9]),
                    });
                    cache.push(MedianCacheEntry {
                        median: xyz(&f[9..12]),
                        excluded: f[12] == "1",
                    });
                }
                "P" => positions.push(xyz(&f[1..4])),
                "I" => {
                    indices = if f[1] == "none" {
                        None
                    } else {
                        Some(nums::<u32>(f[1]))
                    }
                }
                "S" => {
                    segmentation = f[1..]
                        .iter()
                        .map(|s| if *s == "none" { None } else { Some(nums(s)) })
                        .collect()
                }
                "W" => phases.entry(f[1]).or_default().push(SkinVertex {
                    joints: std::array::from_fn(|i| f[i + 2].parse().unwrap()),
                    weights: std::array::from_fn(|i| number(f[i + 6])),
                }),
                "L" => leftover = nums(f[1]),
                _ => panic!("unknown fixture row"),
            }
        }
        let input = SkinningPipelineInput {
            bones: &bones,
            median_cache: &cache,
            positions: &positions,
            triangles: indices
                .as_deref()
                .map_or(Triangles::NonIndexed, Triangles::Indexed),
            rig,
            tracking_distance: tracking,
            head_plane: plane,
            budget: SmootherBudget {
                adjacency: AdjacencyBudget {
                    max_vertices: 100_000,
                    max_triangles: 200_000,
                    max_directed_edges: 1_200_000,
                },
                max_operations: 100_000_000,
            },
            max_median_candidates: 100_000_000,
        };
        let result = calculate_skinning_pipeline(input);
        let names: Vec<_> = bones.iter().map(|b| b.name.to_lowercase()).collect();
        let compact = calculate_skinning_pipeline_rows(input, Some(&names));
        if error != "-" {
            assert!(
                matches!(result, Err(SkinningPipelineError::Median(_)))
                    && matches!(compact, Err(SkinningPipelineError::Median(_))),
                "{name}: {result:?}"
            );
        } else {
            let result = result.unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(
                result.median.segmentation, segmentation,
                "{name}: segmentation"
            );
            compare(name, "median", &result.median.rows, &phases["median"]);
            compare(
                name,
                "extremity",
                &result.extremity.rows,
                &phases["extremity"],
            );
            compare(name, "smoother", &result.smoother.rows, &phases["smoother"]);
            compare(
                name,
                "normalized",
                &result.normalized,
                &phases["normalized"],
            );
            if let Some(head) = result.head {
                compare(name, "head", &head.rows, &phases["head"]);
            } else {
                assert!(!phases.contains_key("head"));
            }
            compare(name, "final", &result.rows, &phases["final"]);
            compare(name, "compact", &compact.unwrap(), &phases["final"]);
            assert_eq!(result.leftover_incorrect_vertices, leftover);
            total_rows += positions.len();
            accepted += 1;
        }
        total_cases += 1;
        println!(
            "{name}: {} vertices, {} bones, {} phases {}",
            positions.len(),
            bones.len(),
            phases.len(),
            if error == "-" { "EXACT" } else { "REFUSED" }
        );
    }
    assert!(total_cases >= 12 && accepted + 1 == total_cases);
    println!("Actual public Three pipeline: {accepted}/{total_cases} accepted exact, 1 intentional native refusal, {total_rows} accepted vertex rows per final phase");
}
