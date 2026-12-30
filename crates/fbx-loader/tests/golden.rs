//! Independent original authored FBX structural and animation regression.
//! Source oracle: owned-loader-raw-oracle.json, derived from raw Blender
//! parser records, not this Rust loader's output. No third-party model input.
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::collections::HashSet;
use std::path::PathBuf;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-multijoint-textured.fbx")
}

fn golden() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/owned-loader-raw-oracle.json"))
        .expect("golden json")
}

fn load_fixture() -> fbx::Scene {
    let bytes = std::fs::read(fixture_path()).expect("fixture readable");
    fbx::load(&bytes).expect("fixture parses")
}

#[test]
fn shared_bone_set_matches_golden_exactly() {
    let scene = load_fixture();
    let g = golden();
    let golden_names: HashSet<String> = g["bones"]
        .as_array()
        .expect("golden bones")
        .iter()
        .map(|v| v.as_str().expect("str").replace(':', ""))
        .collect();
    let ours: HashSet<String> = scene
        .bones
        .iter()
        .map(|b| b.normalized_name.clone())
        .collect();
    assert_eq!(
        scene.bones.len(),
        65,
        "65 independently authored shared bones"
    );
    assert_eq!(
        ours, golden_names,
        "normalized bone names must match independent raw Model records exactly"
    );
    let raw_parents = g["bone_parents"]
        .as_object()
        .expect("raw bone parent records");
    assert_eq!(raw_parents.len(), 64);
    for bone in &scene.bones {
        let parent = bone
            .parent_node
            .and_then(|id| scene.bones.iter().find(|p| p.node_indices.contains(&id)));
        let expected = raw_parents.get(&bone.name).and_then(|v| v.as_str());
        assert_eq!(
            parent.map(|p| p.name.as_str()),
            expected,
            "source parent: {}",
            bone.name
        );
    }
    // Raw names keep the namespace; normalized ones never contain ':'.
    assert!(scene.bones.iter().any(|b| b.name.contains(':')));
    assert!(scene.bones.iter().all(|b| !b.normalized_name.contains(':')));
}

#[test]
fn meshes_are_indexed_with_raw_verified_counts() {
    let scene = load_fixture();
    let by_name: std::collections::HashMap<&str, &fbx::Mesh> =
        scene.meshes.iter().map(|m| (m.name.as_str(), m)).collect();
    assert_eq!(by_name.len(), 2);
    for name in ["AuthoredPanelsA", "AuthoredPanelsB"] {
        let surface = by_name.get(name).expect("authored panel");
        assert_eq!(surface.vertices.len(), 325);
        assert_eq!(surface.corner_to_vertex.len(), 455);
        assert_eq!(surface.triangles.len(), 195);
        assert_eq!(surface.triangles.len() * 3, 585);
    }
    for mesh in scene.meshes.iter() {
        assert!(!mesh.triangles.is_empty(), "{} has geometry", mesh.name);
        // Every triangle index must address a control point (remap applied).
        let n = mesh.vertices.len() as u32;
        assert!(
            mesh.triangles.iter().flatten().all(|&i| i < n),
            "{} triangle indices in range",
            mesh.name
        );
        // Remap entries must address control points too.
        assert!(
            mesh.corner_to_vertex
                .iter()
                .all(|&i| (i as usize) < mesh.vertices.len()),
            "{} remap in range",
            mesh.name
        );
    }
}

#[test]
fn skin_clusters_complete_and_bone_bound() {
    let scene = load_fixture();
    // Raw source: both surfaces share all 65 authored clusters.
    let total: usize = scene
        .meshes
        .iter()
        .filter_map(|m| m.skin.as_ref())
        .map(|s| s.clusters.len())
        .sum();
    assert_eq!(total, 130, "skin cluster total");
    let bone_names: HashSet<&str> = scene.bones.iter().map(|b| b.name.as_str()).collect();
    for mesh in &scene.meshes {
        let Some(skin) = mesh.skin.as_ref() else {
            continue;
        };
        for cluster in &skin.clusters {
            assert!(
                bone_names.contains(cluster.bone_name.as_str()),
                "cluster bone '{}' must be in the shared bone set",
                cluster.bone_name
            );
            assert_eq!(
                cluster.vertices.len(),
                cluster.weights.len(),
                "cluster weights parallel to vertices"
            );
            assert_eq!(
                cluster.vertices.len(),
                6,
                "six source weighted control points per authored cluster"
            );
            // Empty clusters are legal FBX (bones with no authored weights on
            // this mesh); non-empty ones must address real control points.
            if !cluster.vertices.is_empty() {
                assert!(
                    cluster
                        .vertices
                        .iter()
                        .all(|&v| (v as usize) < mesh.vertices.len()),
                    "cluster vertex indices address {} control points",
                    mesh.name
                );
                assert!(
                    cluster.weights.iter().all(|w| w.is_finite() && *w >= 0.0),
                    "weights finite and non-negative"
                );
            }
        }
    }
}

#[test]
fn clips_cover_golden_nonempty_takes_and_skip_empty() {
    // The independently authored boundary file has one nonempty Scene stack
    // and a newly inserted empty stack/layer with no connected curve nodes.
    let bytes = std::fs::read(fixture_path().with_file_name("owned-loader-empty-take.fbx"))
        .expect("empty take boundary fixture");
    let scene = fbx::load(&bytes).expect("both stacks parse");
    assert!(
        scene.stack_errors.is_empty(),
        "both stacks baked without error"
    );
    assert_eq!(scene.clips.len(), 1, "empty stack must be skipped");
    let clip = &scene.clips[0];
    assert_eq!(clip.name, "Scene");
    assert!((clip.duration_s - 2.0).abs() <= 1.0 / 30.0);
    let rotations: HashSet<_> = clip
        .tracks
        .iter()
        .filter(|t| t.property == fbx::TrackProperty::Quaternion)
        .map(|t| t.normalized_node.as_str())
        .collect();
    assert_eq!(scene.bones.len(), 65);
    for bone in &scene.bones {
        assert!(
            rotations.contains(bone.normalized_name.as_str()),
            "all 65 authored rotation channels survive: {}",
            bone.name
        );
    }
}

#[test]
fn tracks_are_well_formed_and_bone_bound() {
    let scene = load_fixture();
    let bone_names: HashSet<String> = scene
        .bones
        .iter()
        .map(|b| b.normalized_name.clone())
        .chain(
            scene
                .ancestor_nodes
                .iter()
                .map(|n| fbx::normalize_fbx_name(&n.name)),
        )
        .collect();
    assert_eq!(scene.clips.len(), 1);
    for clip in &scene.clips {
        assert!(!clip.tracks.is_empty());
        for track in &clip.tracks {
            assert!(
                bone_names.contains(track.normalized_node.as_str()),
                "track node '{}' must be a known bone or source ancestor",
                track.normalized_node
            );
            assert_eq!(
                track.values.len(),
                track.times.len() * track.property.dim(),
                "track value arity"
            );
            assert!(
                track.times.windows(2).all(|w| w[0] <= w[1]),
                "times ascending"
            );
            assert!(track.times.iter().all(|t| t.is_finite()));
            assert!(track.values.iter().all(|v| v.is_finite()));
        }
    }
}

#[test]
fn golden_fixture_parses_clean() {
    let scene = load_fixture();
    assert_eq!(scene.warnings, 0, "owned fixture: 0 warnings");
    assert_eq!(scene.unsupported, 0, "owned fixture: 0 unsupported");
}

#[test]
fn garbage_input_fails_gracefully() {
    let err = fbx::load(b"this is not an fbx file").expect_err("must fail");
    assert!(format!("{err}").contains("fbx load failed"));
}
