//! Independent authored geometry/skin/animation export roundtrip.
//! Source cardinalities are verified against raw FBX records, not Rust output.
use mesh2motion_rust_fork_desktop_fbx as fbx;
use mesh2motion_rust_fork_desktop_fbx::export::{export, from_loader_scene, ExportScene};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-multijoint-textured.fbx")
}

fn golden() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/owned-loader-raw-oracle.json"))
        .expect("golden json")
}

fn golden_bone_names() -> HashSet<String> {
    golden()["bones"]
        .as_array()
        .expect("golden bones")
        .iter()
        .map(|v| v.as_str().expect("str").replace(':', ""))
        .collect()
}

fn roundtrip() -> (ExportScene, Vec<u8>, fbx::Scene) {
    let bytes = std::fs::read(fixture_path()).expect("fixture readable");
    let scene = fbx::load(&bytes).expect("fixture parses");
    let export_scene = from_loader_scene(&scene).expect("conversion");
    let out = export(&export_scene).expect("export");
    let reimported = fbx::load(&out).expect("re-import of exported file");
    (export_scene, out, reimported)
}

#[test]
fn export_has_valid_header() {
    let (_, out, _) = roundtrip();
    assert_eq!(&out[..23], b"Kaydara FBX Binary  \x00\x1a\x00");
    assert_eq!(u32::from_le_bytes(out[23..27].try_into().unwrap()), 7400);
}

#[test]
fn roundtrip_bone_set_matches_golden_exactly() {
    let (export_scene, _, re) = roundtrip();
    // Export side: clean shared set, hierarchy present. The golden's root
    // bone hangs under the emitted root-Null ancestor (the source's own root
    // node), so "rooted" means None/Root/Ancestor — not necessarily a bone.
    assert_eq!(export_scene.bones.len(), 65);
    assert!(
        export_scene.bones.iter().any(|b| {
            matches!(
                b.parent,
                None | Some(fbx::export::ExportParent::Root)
                    | Some(fbx::export::ExportParent::Ancestor(_))
            )
        }),
        "at least one rooted bone (bone, ancestor-null or scene root)"
    );
    assert!(
        export_scene
            .bones
            .iter()
            .filter(|b| b.parent.is_some())
            .count()
            >= 60,
        "hierarchy mostly connected"
    );
    // Re-import side: normalized names == golden exact set.
    let ours: HashSet<String> = re.bones.iter().map(|b| b.normalized_name.clone()).collect();
    assert_eq!(
        ours,
        golden_bone_names(),
        "re-imported bone names == golden"
    );
    assert_eq!(re.bones.len(), 65, "shared bone set survives roundtrip");
}

#[test]
fn roundtrip_geometry_is_deindexed_corner_form() {
    let (_, _, re) = roundtrip();
    let by_name: HashMap<&str, &fbx::Mesh> =
        re.meshes.iter().map(|m| (m.name.as_str(), m)).collect();
    assert_eq!(by_name.len(), 2);
    for name in ["AuthoredPanelsA", "AuthoredPanelsB"] {
        let panel = by_name.get(name).expect("authored panel");
        assert_eq!(panel.triangles.len(), 195);
        assert_eq!(panel.vertices.len(), 585);
        assert!(panel.triangles.iter().flatten().all(|&i| i < 585));
    }
}

#[test]
fn roundtrip_skin_clusters_corner_space_and_bone_bound() {
    let (export_scene, _, re) = roundtrip();
    // Export side: corner-space indices (reference convention), bone-bound.
    let mut total_entries = 0;
    for mesh in &export_scene.meshes {
        let max_corners = mesh.corners.len() as u32;
        for cluster in &mesh.clusters {
            assert!(cluster.bone < export_scene.bones.len());
            assert_eq!(cluster.indices.len(), cluster.weights.len());
            total_entries += cluster.indices.len();
            assert!(
                cluster.indices.iter().all(|&i| i < max_corners),
                "cluster indices address corner slots"
            );
        }
    }
    // 585 triangle corners per panel plus 65 mixed-weight corners.
    // The mixed corner belongs to the standalone triangle of each plate.
    assert_eq!(total_entries, 1300, "corner-space cluster entries");
    // Re-import side: clusters survive, bone-bound to the shared set.
    let bone_names: HashSet<&str> = re.bones.iter().map(|b| b.name.as_str()).collect();
    let mut re_clusters = 0;
    for mesh in &re.meshes {
        if let Some(skin) = mesh.skin.as_ref() {
            for cluster in &skin.clusters {
                re_clusters += 1;
                assert!(
                    bone_names.contains(cluster.bone_name.as_str()),
                    "re-imported cluster bone bound"
                );
            }
        }
    }
    assert_eq!(re_clusters, 130, "130 clusters survive roundtrip");
}

#[test]
fn roundtrip_animation_preserves_clip_and_track_volume() {
    let (_, _, re) = roundtrip();
    let take = re
        .clips
        .iter()
        .find(|c| c.name == "Scene")
        .expect("authored Scene clip survives");
    assert!(
        take.tracks.len() >= 65,
        "at least 65 authored rotation channels, got {}",
        take.tracks.len()
    );
    assert!(
        (take.duration_s - 2.0).abs() <= 1.0 / 30.0,
        "duration preserved"
    );
    // Every track node is a known bone; values well-formed.
    let bone_names: HashSet<String> = re
        .bones
        .iter()
        .map(|b| b.normalized_name.clone())
        .chain(
            re.ancestor_nodes
                .iter()
                .map(|n| fbx::normalize_fbx_name(&n.name)),
        )
        .collect();
    for bone in &re.bones {
        assert!(take
            .tracks
            .iter()
            .any(|t| t.property == fbx::TrackProperty::Quaternion
                && t.normalized_node == bone.normalized_name));
    }
    for track in &take.tracks {
        assert!(bone_names.contains(track.normalized_node.as_str()));
        assert_eq!(track.values.len(), track.times.len() * track.property.dim());
        assert!(track.times.windows(2).all(|w| w[0] <= w[1]));
    }
}

#[test]
fn roundtrip_rotation_values_survive_euler_conversion() {
    // The strongest semantics check: quaternion tracks exported as euler
    // curves must re-import to (near-)identical quaternions. If the euler
    // order/convention were wrong, values would diverge wildly.
    let bytes = std::fs::read(fixture_path()).expect("fixture");
    let original = fbx::load(&bytes).expect("parse");
    let export_scene = from_loader_scene(&original).expect("conversion");
    let out = export(&export_scene).expect("export");
    let re = fbx::load(&out).expect("re-import");

    let orig_clip = original
        .clips
        .iter()
        .find(|c| c.name == "Scene")
        .expect("orig clip");
    let re_clip = re
        .clips
        .iter()
        .find(|c| c.name == "Scene")
        .expect("re clip");
    let key = |t: &fbx::Track| (t.normalized_node.clone(), t.property);
    let mut compared = 0;
    let mut max_diff = 0.0f64;
    for rt in &re_clip.tracks {
        let Some(ot) = orig_clip.tracks.iter().find(|t| key(t) == key(rt)) else {
            continue;
        };
        if ot.times.len() != rt.times.len() {
            continue; // keying differs (bake channel selection); skip
        }
        let dim = rt.property.dim();
        for ki in 0..ot.times.len() {
            let oa = &ot.values[ki * dim..ki * dim + dim];
            let rb = &rt.values[ki * dim..ki * dim + dim];
            // Quaternions are double-covered: q and -q are the same
            // rotation; align sign per key before comparing.
            let sign = if dim == 4 {
                let dot: f64 = oa.iter().zip(rb).map(|(a, b)| a * b).sum();
                if dot < 0.0 {
                    -1.0
                } else {
                    1.0
                }
            } else {
                1.0
            };
            for (a, b) in oa.iter().zip(rb) {
                max_diff = max_diff.max((a - sign * b).abs());
            }
        }
        compared += 1;
    }
    assert!(compared >= 20, "enough tracks compared, got {compared}");
    // f32 KeyValueFloat + euler roundtrip: allow generous-but-meaningful slack.
    assert!(
        max_diff < 5e-3,
        "rotation values survive euler conversion, max_diff={max_diff}"
    );
}

#[test]
fn roundtrip_parses_clean() {
    let (_, _, re) = roundtrip();
    assert_eq!(re.warnings, 0, "re-import clean");
    assert_eq!(re.unsupported, 0, "re-import no unsupported features");
}

#[test]
fn export_rejects_unknown_bone_reference() {
    let scene = ExportScene {
        bones: vec![fbx::export::ExportBone {
            name: "root".into(),
            parent: None,
            to_parent: fbx::export::IDENTITY_MAT4,
            to_world: fbx::export::IDENTITY_MAT4,
        }],
        ancestors: vec![],
        meshes: vec![],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        clips: vec![fbx::export::ExportClip {
            name: "clip".into(),
            duration_s: 1.0,
            tracks: vec![fbx::export::ExportTrack {
                target: fbx::export::ExportTrackTarget::Bone(99),
                property: fbx::TrackProperty::Position,
                times: vec![0.0, 1.0],
                values: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            }],
        }],
        source_metadata: None,
    };
    let err = export(&scene).expect_err("must reject unknown bone");
    assert!(format!("{err}").contains("unknown bone"));
}

#[test]
fn empty_scene_exports_valid_file() {
    let scene = ExportScene {
        bones: vec![],
        ancestors: vec![],
        meshes: vec![],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        clips: vec![],
        source_metadata: None,
    };
    let out = export(&scene).expect("empty export");
    assert_eq!(&out[..23], b"Kaydara FBX Binary  \x00\x1a\x00");
    // Re-import must succeed (empty scene).
    let re = fbx::load(&out).expect("empty re-import");
    assert_eq!(re.bones.len(), 0);
    assert_eq!(re.meshes.len(), 0);
    assert_eq!(re.clips.len(), 0);
}
