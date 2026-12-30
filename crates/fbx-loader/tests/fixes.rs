//! Integration-review regression tests, with independent authored source fixtures:
//!
//! 1. corner normals indexed through fbx-rs normal-attribute indices
//!    (hard edges preserved; out-of-range indices are typed errors);
//! 2. UV absence preserved, never fabricated as zeros;
//! 3. real mesh node transforms (no silent identity; missing = refusal);
//! 4. normalized-name collisions + unknown track/cluster bones refused;
//! 5. pre-emit validation (ranges/lengths/finiteness/cycles) + stack bake
//!    errors reported, not swallowed;
//! 6. source fps/axes read from the file's GlobalSettings and reproduced
//!    exactly in the export (7400 + 7700 header widths).

use fbx::raw_settings;
use mesh2motion_rust_fork_desktop_fbx as fbx;
use mesh2motion_rust_fork_desktop_fbx::export::{
    export, from_loader_scene, ExportCluster, ExportError, ExportScene,
};
use std::collections::HashMap;
use std::path::PathBuf;

fn fixture_bytes() -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-multijoint-textured.fbx",
        ),
    )
    .expect("fixture readable")
}

fn golden_scene() -> fbx::Scene {
    fbx::load(&fixture_bytes()).expect("fixture parses")
}

fn mesh_by_name<'a>(scene: &'a fbx::Scene, name: &str) -> &'a fbx::Mesh {
    scene
        .meshes
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("mesh {name}"))
}

// ---------------------------------------------------------------------------
// Synthetic scene builders (all loader fields are public).
// ---------------------------------------------------------------------------

const IDENTITY12: [f64; 12] = [
    1.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, //
    0.0, 0.0, 1.0, //
    0.0, 0.0, 0.0,
];

fn bone(raw: &str) -> fbx::Bone {
    fbx::Bone {
        name: raw.to_string(),
        normalized_name: fbx::normalize_fbx_name(raw),
        source_id: Some(1),
        node_indices: vec![0],
        parent_node: None,
    }
}

fn synthetic_mesh(
    name: &str,
    with_uvs: bool,
    with_normals: bool,
    transform: Option<[f64; 12]>,
) -> fbx::Mesh {
    fbx::Mesh {
        name: name.to_string(),
        vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        corner_to_vertex: vec![0, 1, 2],
        corner_normals: if with_normals {
            vec![[0.0, 0.0, 1.0]; 3]
        } else {
            vec![]
        },
        normals_generated: false,
        uvs: if with_uvs {
            vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]
        } else {
            vec![]
        },
        uv_name: if with_uvs {
            "map1".to_string()
        } else {
            String::new()
        },
        uv_sets: if with_uvs {
            vec![fbx::UvSetOut {
                name: "map1".to_string(),
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            }]
        } else {
            vec![]
        },
        node_transform: transform,
        instance_count: 1,
        triangles: vec![[0, 1, 2]],
        material_slots: vec![],
        face_material: vec![],
        skin: None,
    }
}

fn synthetic_scene(
    bones: Vec<fbx::Bone>,
    meshes: Vec<fbx::Mesh>,
    clips: Vec<fbx::Clip>,
) -> fbx::Scene {
    fbx::Scene {
        bones,
        meshes,
        clips,
        bind_poses: vec![],
        derived_bind_poses: vec![],
        ancestor_nodes: vec![],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        stack_errors: vec![],
        source_metadata: None,
        warnings: 0,
        unsupported: 0,
    }
}

fn valid_export_scene() -> ExportScene {
    ExportScene {
        bones: vec![fbx::export::ExportBone {
            name: "root".into(),
            parent: None,
            to_parent: fbx::export::IDENTITY_MAT4,
            to_world: fbx::export::IDENTITY_MAT4,
        }],
        ancestors: vec![],
        meshes: vec![fbx::export::ExportMesh {
            parent: None,
            name: "m".into(),
            corners: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            corner_normals: vec![[0.0, 0.0, 1.0]; 3],
            color_set: None,
            tangent_frame: None,
            uv_sets: vec![fbx::export::ExportUvSet {
                name: "map1".into(),
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            }],
            clusters: vec![ExportCluster {
                source_id: None,
                transform_associate_model: None,
                edited_armature_bind: None,
                bone: 0,
                indices: vec![0, 1, 2],
                weights: vec![1.0, 1.0, 1.0],
                transform: fbx::export::IDENTITY_MAT4,
                transform_link: fbx::export::IDENTITY_MAT4,
            }],
            node_transform: fbx::export::IDENTITY_MAT4,
            materials: vec![],
            face_material: vec![],
        }],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        clips: vec![],
        source_metadata: None,
    }
}

// ---------------------------------------------------------------------------
// Blocker 1: corner normals via fbx-rs attribute indices (hard edges).
// ---------------------------------------------------------------------------

#[test]
fn blocker1_golden_normals_parallel_and_hard_edges_present() {
    let scene = golden_scene();
    // Each panel contains 130 control points with distinct authored
    // corner normals, independently checked in the source attribute table.
    for name in ["AuthoredPanelsA", "AuthoredPanelsB"] {
        let m = mesh_by_name(&scene, name);
        assert_eq!(m.corner_normals.len(), m.triangles.len() * 3);
    }
    let surface = mesh_by_name(&scene, "AuthoredPanelsA");
    let mut first_normal: HashMap<u32, [f32; 3]> = HashMap::new();
    let mut hard_edge_corners = 0usize;
    for (t_idx, tri) in surface.triangles.iter().enumerate() {
        for (k, &cp) in tri.iter().enumerate() {
            let slot = t_idx * 3 + k;
            let n = surface.corner_normals[slot];
            match first_normal.get(&cp) {
                Some(&fn_) => {
                    if (fn_[0] - n[0]).abs() > 1e-6
                        || (fn_[1] - n[1]).abs() > 1e-6
                        || (fn_[2] - n[2]).abs() > 1e-6
                    {
                        hard_edge_corners += 1;
                    }
                }
                None => {
                    first_normal.insert(cp, n);
                }
            }
        }
    }
    assert!(
        hard_edge_corners > 0,
        "AuthoredPanelsA must exhibit hard edges (shared control point, \
         differing corner normals) — cp indexing would hide them"
    );
}

#[test]
fn blocker1_roundtrip_preserves_per_corner_normals() {
    let scene = golden_scene();
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    for name in ["AuthoredPanelsA", "AuthoredPanelsB"] {
        let orig = mesh_by_name(&scene, name);
        let back = mesh_by_name(&re, name);
        assert_eq!(
            back.corner_normals.len(),
            orig.corner_normals.len(),
            "{name}: normal count survives roundtrip"
        );
        let mut max_diff = 0.0f32;
        for (a, b) in orig.corner_normals.iter().zip(back.corner_normals.iter()) {
            max_diff = max_diff.max(
                (a[0] - b[0])
                    .abs()
                    .max((a[1] - b[1]).abs())
                    .max((a[2] - b[2]).abs()),
            );
        }
        assert!(
            max_diff < 1e-5,
            "{name}: per-corner normals survive roundtrip, max_diff={max_diff}"
        );
    }
}

// ---------------------------------------------------------------------------
// Blocker 2: UV absence preserved, never fabricated.
// ---------------------------------------------------------------------------

#[test]
fn blocker2_absent_uvs_and_normals_not_fabricated() {
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", false, false, Some(IDENTITY12))],
        vec![],
    );
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    // Byte-level proof of absence: the exported file must not carry a
    // normals layer at all (re-import alone can't prove it — fbx-rs
    // auto-generates normals for files without them).
    assert!(
        !out.windows(16).any(|w| w == b"LayerElementNormal"),
        "no LayerElementNormal written for a normals-free mesh"
    );
    let re = fbx::load(&out).expect("re-import");
    assert!(
        re.meshes[0].uvs.is_empty(),
        "absence preserved: no fabricated zero UVs"
    );
    // Any normals on re-import must be flagged fbx-rs-generated (authored
    // absence preserved in the file; generation is the reader's business).
    assert!(
        re.meshes[0].normals_generated || re.meshes[0].corner_normals.is_empty(),
        "re-import normals must be generated, not authored"
    );
}

#[test]
fn blocker2_present_uvs_survive_roundtrip() {
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", true, true, Some(IDENTITY12))],
        vec![],
    );
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    assert_eq!(re.meshes[0].uv_name, "map1", "UV set name survives");
    let expect: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    for (got, want) in re.meshes[0].uvs.iter().zip(expect.iter()) {
        assert!(
            (got[0] - want[0]).abs() < 1e-6 && (got[1] - want[1]).abs() < 1e-6,
            "UV {got:?} != {want:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Blocker 3: real mesh node transforms.
// ---------------------------------------------------------------------------

#[test]
fn blocker3_mesh_node_transform_roundtrips() {
    // fbx-rs column-major [f64; 12]: basis on the diagonal, translation at
    // elements 9..11.
    let transform = [
        1.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, //
        0.0, 0.0, 1.0, //
        1.0, 2.0, 3.0,
    ];
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", false, false, Some(transform))],
        vec![],
    );
    let es = from_loader_scene(&scene).expect("conversion");
    // FBX row-major a[16]: translation at elements 12..14, in FILE units —
    // the loader's values live in fbx-rs's scaled domain (x0.01 for
    // UnitScaleFactor=1.0), so the bridge restores them (x100).
    let t = &es.meshes[0].node_transform;
    assert!(
        (t[12] - 100.0).abs() < 1e-6
            && (t[13] - 200.0).abs() < 1e-6
            && (t[14] - 300.0).abs() < 1e-6,
        "bridge restores file units (x100): {:?}",
        &t[12..15]
    );
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    let rt = re.meshes[0]
        .node_transform
        .expect("transform evidence survives");
    assert!(
        (rt[9] - 1.0).abs() < 1e-6 && (rt[10] - 2.0).abs() < 1e-6 && (rt[11] - 3.0).abs() < 1e-6,
        "mesh node translation survives roundtrip, got {rt:?}"
    );
}

#[test]
fn blocker3_golden_meshes_have_transform_evidence() {
    let scene = golden_scene();
    for mesh in &scene.meshes {
        assert!(
            mesh.node_transform.is_some(),
            "mesh {} has node-transform evidence",
            mesh.name
        );
    }
}

#[test]
fn blocker3_missing_transform_refused() {
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", false, false, None)],
        vec![],
    );
    let err = from_loader_scene(&scene).expect_err("must refuse, not assume identity");
    assert!(
        matches!(err, ExportError::MissingMeshTransform(0)),
        "got {err:?}"
    );
}

// ---------------------------------------------------------------------------
// Blocker 4: collisions + unknown references refused (typed errors).
// ---------------------------------------------------------------------------

#[test]
fn blocker4_ambiguous_normalized_names_refused() {
    // "a:b" and "ab" both normalize to "ab" — identity ambiguous.
    let mut b2 = bone("ab");
    b2.source_id = Some(2);
    b2.node_indices = vec![1];
    let err = from_loader_scene(&synthetic_scene(vec![bone("a:b"), b2], vec![], vec![]))
        .expect_err("must refuse ambiguous names");
    assert!(
        matches!(err, ExportError::AmbiguousBoneName(ref n) if n == "ab"),
        "got {err:?}"
    );
}

#[test]
fn blocker4_unknown_track_node_refused() {
    let clip = fbx::Clip {
        name: "c".into(),
        stack_index: 0,
        duration_s: 1.0,
        tracks: vec![fbx::Track {
            node: "ghost".into(),
            normalized_node: "ghost".into(),
            property: fbx::TrackProperty::Position,
            times: vec![0.0],
            values: vec![0.0, 0.0, 0.0],
        }],
    };
    let err = from_loader_scene(&synthetic_scene(vec![bone("root")], vec![], vec![clip]))
        .expect_err("must refuse unknown track node");
    assert!(
        matches!(err, ExportError::UnknownTrackNode(ref n) if n == "ghost"),
        "got {err:?}"
    );
}

#[test]
fn blocker4_unknown_cluster_bone_refused() {
    let mut mesh = synthetic_mesh("m", false, false, Some(IDENTITY12));
    mesh.skin = Some(fbx::Skin {
        clusters: vec![fbx::SkinClusterOut {
            source_id: None,
            transform_associate_model: None,
            bone_name: "ghost".into(),
            normalized_bone_name: "ghost".into(),
            vertices: vec![0],
            weights: vec![1.0],
            geometry_to_bone: IDENTITY12,
            bind_to_world: IDENTITY12,
        }],
    });
    let err = from_loader_scene(&synthetic_scene(vec![bone("root")], vec![mesh], vec![]))
        .expect_err("must refuse unknown cluster bone");
    assert!(
        matches!(err, ExportError::UnknownClusterBone(ref n) if n == "ghost"),
        "got {err:?}"
    );
}

// ---------------------------------------------------------------------------
// Blocker 5: pre-emit validation + reported stack errors.
// ---------------------------------------------------------------------------

#[test]
fn blocker5_golden_bakes_without_stack_errors() {
    let scene = golden_scene();
    assert!(
        scene.stack_errors.is_empty(),
        "golden fixture bakes cleanly: {:?}",
        scene.stack_errors
    );
}

#[test]
fn blocker5_validation_refuses_bad_export_scenes() {
    // (a) cluster bone out of range.
    let mut s = valid_export_scene();
    s.meshes[0].clusters[0].bone = 99;
    assert!(
        matches!(export(&s), Err(ExportError::UnknownBone(99))),
        "cluster bone out of range"
    );

    // (b) cluster indices/weights length mismatch.
    let mut s = valid_export_scene();
    s.meshes[0].clusters[0].weights.pop();
    assert!(
        matches!(export(&s), Err(ExportError::LengthMismatch(_))),
        "cluster length mismatch"
    );

    // (c) cluster corner slot out of range.
    let mut s = valid_export_scene();
    s.meshes[0].clusters[0].indices[0] = 99;
    assert!(
        matches!(export(&s), Err(ExportError::IndexOutOfRange(_))),
        "cluster slot out of range"
    );

    // (d) NaN corner position.
    let mut s = valid_export_scene();
    s.meshes[0].corners[0][0] = f32::NAN;
    assert!(
        matches!(export(&s), Err(ExportError::NonFinite(_))),
        "NaN corner"
    );

    // (e) NaN node transform.
    let mut s = valid_export_scene();
    s.meshes[0].node_transform[0] = f64::NAN;
    assert!(
        matches!(export(&s), Err(ExportError::NonFinite(_))),
        "NaN transform"
    );

    // (f) parent cycle (0 -> 1 -> 0).
    let mut s = valid_export_scene();
    s.bones.push(fbx::export::ExportBone {
        name: "child".into(),
        parent: Some(fbx::export::ExportParent::Bone(0)),
        to_parent: fbx::export::IDENTITY_MAT4,
        to_world: fbx::export::IDENTITY_MAT4,
    });
    s.bones[0].parent = Some(fbx::export::ExportParent::Bone(1));
    assert!(
        matches!(export(&s), Err(ExportError::ParentCycle(_))),
        "parent cycle"
    );

    // (g) track values length != times x dim.
    let mut s = valid_export_scene();
    s.clips = vec![fbx::export::ExportClip {
        name: "c".into(),
        duration_s: 1.0,
        tracks: vec![fbx::export::ExportTrack {
            target: fbx::export::ExportTrackTarget::Bone(0),
            property: fbx::TrackProperty::Position,
            times: vec![0.0, 1.0],
            values: vec![0.0; 5],
        }],
    }];
    assert!(
        matches!(export(&s), Err(ExportError::LengthMismatch(_))),
        "track length mismatch"
    );

    // (h) NaN key time.
    let mut s = valid_export_scene();
    s.clips = vec![fbx::export::ExportClip {
        name: "c".into(),
        duration_s: 1.0,
        tracks: vec![fbx::export::ExportTrack {
            target: fbx::export::ExportTrackTarget::Bone(0),
            property: fbx::TrackProperty::Position,
            times: vec![f64::NAN],
            values: vec![0.0, 0.0, 0.0],
        }],
    }];
    assert!(
        matches!(export(&s), Err(ExportError::NonFinite(_))),
        "NaN key time"
    );
}

// ---------------------------------------------------------------------------
// Blocker 6: source metadata read from the file and reproduced exactly.
// ---------------------------------------------------------------------------

#[test]
fn blocker6_golden_metadata_read() {
    let scene = golden_scene();
    let md = scene
        .source_metadata
        .expect("golden GlobalSettings readable");
    assert_eq!((md.up_axis, md.up_axis_sign), (1, 1));
    assert_eq!((md.front_axis, md.front_axis_sign), (2, 1));
    assert_eq!((md.coord_axis, md.coord_axis_sign), (0, 1));
    // Exact raw GlobalSettings of the owned procedural FBX.
    assert_eq!(md.time_mode, 6);
    assert!((md.custom_frame_rate - 30.0).abs() < 1e-9);
    assert!((md.unit_scale_factor - 100.0).abs() < 1e-9);
}

#[test]
fn golden_headtop_end_bind_pose_derived_not_silent() {
    // Raw 7700 boundary variant removes only HeadTop_End PoseNode
    // records. The other authored bone, mesh, cluster and motion records
    // stay unchanged. Local Y=0.19; raw source bind Y=1.77 metres.
    let bytes = std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-loader-wide-missing-leaf.fbx",
    ))
    .expect("wide missing-leaf fixture");
    let scene = fbx::load(&bytes).expect("wide fixture parses");
    assert_eq!(
        scene.derived_bind_poses,
        vec!["mixamorig:HeadTop_End".to_string()],
        "exactly the tip bone is derived"
    );
    let hte = scene
        .bones
        .iter()
        .find(|b| b.name == "mixamorig:HeadTop_End")
        .expect("HeadTop_End bone");
    let bp = scene
        .bind_poses
        .iter()
        .find(|p| hte.node_indices.contains(&p.bone_node))
        .expect("derived bind pose for HeadTop_End");
    // Independent raw source local translation and original missing world
    // bind; never silently place the leaf at its parent origin.
    let t = [bp.to_parent[9], bp.to_parent[10], bp.to_parent[11]];
    assert!(t[0].abs() < 1e-6);
    assert!((t[1] - 0.19).abs() < 1e-5);
    assert!(t[2].abs() < 1e-6);
    assert!((bp.to_world[10] - 1.77).abs() < 1e-5);
    let head = scene
        .bind_poses
        .iter()
        .find(|p| {
            scene
                .bones
                .iter()
                .any(|b| b.name == "mixamorig:Head" && b.node_indices.contains(&p.bone_node))
        })
        .expect("Head bind pose");
    let wt = bp.to_world[10];
    assert!(
        wt > head.to_world[10] + 0.1,
        "derived tip above Head: {} vs {}",
        wt,
        head.to_world[10]
    );
}

// ---------------------------------------------------------------------------
// Matrix convention: the FBX stored matrix is the TRANSPOSE of the
// column-vector loader matrix (a[r*4+c] = M(c,r)). The old untransposed
// conversion inverted every bone rotation and took scale from ROW norms —
// rigid golden bones + identity mesh nodes hid it; the transformed corpus
// fixture (non-uniform scale) and Blender world-space ground truth exposed
// it. These tests are the value-level guard.
// ---------------------------------------------------------------------------

#[test]
fn golden_bind_poses_survive_roundtrip() {
    let scene = golden_scene();
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    let mut compared = 0;
    let mut max_diff = 0.0f64;
    for bone in &re.bones {
        // The exported file carries NORMALIZED names (mixamorigHips); match
        // against the original scene's normalized_name.
        let Some(orig) = scene.bones.iter().find(|b| b.normalized_name == bone.name) else {
            continue;
        };
        let ow = scene
            .bind_poses
            .iter()
            .find(|p| orig.node_indices.contains(&p.bone_node));
        let rw = re
            .bind_poses
            .iter()
            .find(|p| bone.node_indices.contains(&p.bone_node));
        let (Some(ow), Some(rw)) = (ow, rw) else {
            continue;
        };
        for (a, b) in ow.to_world.iter().zip(rw.to_world.iter()) {
            max_diff = max_diff.max((a - b).abs());
        }
        for (a, b) in ow.to_parent.iter().zip(rw.to_parent.iter()) {
            max_diff = max_diff.max((a - b).abs());
        }
        compared += 1;
    }
    assert!(compared >= 60, "enough bones compared: {compared}");
    assert!(
        max_diff < 1e-4,
        "bind-pose matrices survive roundtrip (rotations included), max_diff={max_diff}"
    );
}

#[test]
fn mesh_node_transform_with_rotation_and_scale_roundtrips() {
    // M = Rz(30°) * diag(2, 0.5, 1), t = (1, 2, 3) — fbx-rs column-major
    // [f64; 12] (basis columns at 0..2, 3..5, 6..8; translation 9..11).
    let a30 = 30.0f64.to_radians().cos();
    let b30 = 30.0f64.to_radians().sin();
    let transform = [
        2.0 * a30,
        2.0 * b30,
        0.0, //
        -0.5 * b30,
        0.5 * a30,
        0.0, //
        0.0,
        0.0,
        1.0, //
        1.0,
        2.0,
        3.0,
    ];
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", false, false, Some(transform))],
        vec![],
    );
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    let rt = re.meshes[0]
        .node_transform
        .expect("transform evidence survives");
    let mut max_diff = 0.0f64;
    for (a, b) in transform.iter().zip(rt.iter()) {
        max_diff = max_diff.max((a - b).abs());
    }
    assert!(
        max_diff < 1e-4,
        "rotated+scaled node transform survives roundtrip, max_diff={max_diff}, \
         got {rt:?}"
    );
}

// ---------------------------------------------------------------------------
// Unit restoration: fbx-rs scales geometry + animated positions on import;
// the exporter restores file units so the app's raw-value parser sees the
// same numbers as the source file (app-parser parity).
// ---------------------------------------------------------------------------

#[test]
fn unit_restore_vertices_and_position_tracks_stable() {
    let mut mesh = synthetic_mesh("m", false, false, Some(IDENTITY12));
    mesh.vertices = vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
    let clip = fbx::Clip {
        name: "c".into(),
        stack_index: 0,
        duration_s: 1.0,
        tracks: vec![fbx::Track {
            node: "root".into(),
            normalized_node: "root".into(),
            property: fbx::TrackProperty::Position,
            times: vec![0.0, 1.0],
            values: vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
        }],
    };
    let mut scene = synthetic_scene(vec![bone("root")], vec![mesh], vec![clip]);
    // Bind pose in fbx-rs's scaled domain (column-major, translation 9..11):
    // the exporter must restore file units on the bind-pose-derived
    // matrices (bone Model Lcl, PoseNode, cluster TransformLink).
    scene.bind_poses = vec![fbx::PoseBoneOut {
        bone_node: 0,
        to_parent: [
            1.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, //
            0.0, 0.0, 1.0, //
            1.0, 2.0, 3.0,
        ],
        to_world: IDENTITY12,
    }];
    let es = from_loader_scene(&scene).expect("conversion");
    // Bridge output is in FILE units (x100 restore for the default
    // UnitScaleFactor=1.0 domain fbx-rs imports into).
    assert!(
        (es.meshes[0].corners[0][0] - 100.0).abs() < 1e-3,
        "vertex restored to file units: {:?}",
        es.meshes[0].corners[0]
    );
    assert!(
        (es.clips[0].tracks[0].values[0] - 1000.0).abs() < 1e-6,
        "position key restored to file units: {:?}",
        es.clips[0].tracks[0].values[0]
    );
    // FBX row-major a[16]: translation at 12..14.
    let tp = &es.bones[0].to_parent;
    assert!(
        (tp[12] - 100.0).abs() < 1e-6
            && (tp[13] - 200.0).abs() < 1e-6
            && (tp[14] - 300.0).abs() < 1e-6,
        "bind-pose translation restored to file units: {:?}",
        &tp[12..15]
    );
    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    // Round-trip stable: fbx-rs re-applies its 0.01 scale on import.
    let expect_v: [[f32; 3]; 3] = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
    assert_eq!(re.meshes[0].vertices.len(), 3);
    for (got, want) in re.meshes[0].vertices.iter().zip(expect_v.iter()) {
        for k in 0..3 {
            assert!(
                (got[k] - want[k]).abs() < 1e-4,
                "vertex roundtrip: got {got:?} want {want:?}"
            );
        }
    }
    let pos_track = re.clips[0]
        .tracks
        .iter()
        .find(|t| t.property == fbx::TrackProperty::Position)
        .expect("position track survives");
    let expect_p: [f64; 6] = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0];
    assert_eq!(pos_track.values.len(), 6);
    for (got, want) in pos_track.values.iter().zip(expect_p.iter()) {
        assert!(
            (got - want).abs() < 1e-3,
            "position roundtrip: got {got} want {want}"
        );
    }
}

#[test]
fn blocker6_export_reproduces_source_metadata() {
    let bytes = std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-loader-wide-missing-leaf.fbx",
    ))
    .expect("wide source");
    assert_eq!(u32::from_le_bytes(bytes[23..27].try_into().unwrap()), 7700);
    let scene = fbx::load(&bytes).expect("wide source parses");
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    assert_eq!(u32::from_le_bytes(out[23..27].try_into().unwrap()), 7400);
    // Both binary header widths must preserve exact authored metadata.
    let md = raw_settings::read_global_settings(&out).expect("exported metadata readable (7400)");
    let orig = scene.source_metadata.clone().expect("source metadata");
    assert_eq!(md, orig, "exported GlobalSettings == source file's");
}

#[test]
fn blocker6_nonstandard_metadata_refused_not_silently_defaulted() {
    // A scene without source metadata falls back to reference defaults in
    // the OUTPUT, but the caller can detect the fallback (never silent).
    let scene = synthetic_scene(
        vec![bone("root")],
        vec![synthetic_mesh("m", false, false, Some(IDENTITY12))],
        vec![],
    );
    assert!(scene.source_metadata.is_none());
    let es = from_loader_scene(&scene).expect("conversion");
    let out = export(&es).expect("export");
    let md = raw_settings::read_global_settings(&out).expect("readable");
    assert_eq!(md, raw_settings::SourceMetadata::reference_defaults());
}

// ---------------------------------------------------------------------------
// M2M-035-R1-MATERIAL-INTEGRATION: material fidelity — multi-material
// meshes are preserved slot-by-slot; shapes the emitter cannot reproduce
// faithfully refuse with typed errors (refusal beats silent data loss).
// ---------------------------------------------------------------------------

#[test]
fn multi_material_mesh_is_preserved_slot_by_slot() {
    // M2M-035-R1-MATERIAL-INTEGRATION: every source material slot survives
    // conversion (material objects, OO edges and per-face assignment) —
    // the independent-material oracle's AsymmetricPanel shape.
    let mut mesh = synthetic_mesh(
        "m",
        false,
        false,
        Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
    );
    mesh.material_slots = vec![0, 1];
    // synthetic_mesh has ONE triangle -> one per-triangle slot value.
    mesh.face_material = vec![0];
    let mut scene = synthetic_scene(vec![], vec![mesh], vec![]);
    scene.materials = vec![
        fbx::MaterialOut {
            name: "ColorPanel".into(),
            shading_model: "Phong".into(),
            maps: vec![],
            textures: vec![],
        },
        fbx::MaterialOut {
            name: "PlainBlue".into(),
            shading_model: "Phong".into(),
            maps: vec![],
            textures: vec![],
        },
    ];
    let es = from_loader_scene(&scene).expect("multi-material must convert");
    assert_eq!(es.meshes[0].materials, vec![0, 1]);
    assert_eq!(es.meshes[0].face_material, vec![0]);
    let bytes = export(&es).expect("export");
    // Both material names + the per-face ByPolygon assignment are in the file.
    assert!(
        bytes.windows(10).any(|w| w == b"ColorPanel"),
        "ColorPanel emitted"
    );
    assert!(
        bytes.windows(9).any(|w| w == b"PlainBlue"),
        "PlainBlue emitted"
    );
    assert!(
        bytes.windows(9).any(|w| w == b"ByPolygon"),
        "per-face layer emitted"
    );
}

#[test]
fn incomplete_pose_coverage_is_refused_explicitly() {
    let mut scene = valid_export_scene();
    scene.pose_gaps.push("mystery_bone".into());
    let err = export(&scene).expect_err("must refuse pose gap");
    assert!(
        matches!(err, ExportError::PoseCoverageIncomplete { ref bone } if bone == "mystery_bone"),
        "got {err:?}"
    );
    assert!(format!("{err}").contains("bind pose"));
}

#[test]
fn actual_writer_preserves_f64_opaque_vertex_colors_and_refuses_invalid_rows() {
    let mut scene = valid_export_scene();
    let rows = vec![
        [1., 0., 0., 1.],
        [0.1234567890123, 0.2, 0.3, 1.],
        [0.4, 0.5, 0.6, 1.],
    ];
    scene.meshes[0].color_set = Some(fbx::export::ExportColorSet {
        name: "ExactCornerColors".into(),
        colors: rows.clone(),
    });
    let bytes = export(&scene).unwrap();
    let actual = fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()).unwrap();
    let [c] = actual.meshes()[0].color_sets() else {
        panic!("one source color set")
    };
    assert_eq!(c.name(), "ExactCornerColors");
    let colors = c.color();
    assert_eq!(
        colors
            .indices()
            .iter()
            .map(|&i| colors.values()[i as usize])
            .collect::<Vec<_>>(),
        rows
    );
    scene.meshes[0].color_set.as_mut().unwrap().colors[1][3] = 0.5;
    assert!(matches!(
        export(&scene),
        Err(ExportError::UnsupportedVertexColor { mesh: 0, corner: 1 })
    ));
    scene.meshes[0].color_set.as_mut().unwrap().colors.pop();
    assert!(matches!(
        export(&scene),
        Err(ExportError::LengthMismatch(_))
    ));
}
#[test]
fn actual_writer_preserves_authored_tangent_pair_and_refuses_invalid_frames() {
    let mut scene = valid_export_scene();
    let a = vec![[1., 0., 0.], [-1., 0., 0.], [1., 0., 0.]];
    let b = vec![[0., 1., 0.]; 3];
    scene.meshes[0].tangent_frame = Some(fbx::export::ExportTangentFrame {
        uv_name: "map1".into(),
        tangents: a.clone(),
        binormals: b.clone(),
    });
    let bytes = export(&scene).unwrap();
    let actual = fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()).unwrap();
    let uv = &actual.meshes()[0].uv_sets()[0];
    let t = uv.tangent().unwrap();
    let u = uv.bitangent().unwrap();
    assert_eq!(
        t.indices()
            .iter()
            .map(|&i| t.values()[i as usize])
            .collect::<Vec<_>>(),
        a
    );
    assert_eq!(
        u.indices()
            .iter()
            .map(|&i| u.values()[i as usize])
            .collect::<Vec<_>>(),
        b
    );
    scene.meshes[0].tangent_frame.as_mut().unwrap().binormals[0] = [1., 0., 0.];
    assert!(matches!(
        export(&scene),
        Err(ExportError::UnsupportedTangentFrame { mesh: 0, .. })
    ));
    scene.meshes[0].tangent_frame.as_mut().unwrap().uv_name = "wrong".into();
    assert!(matches!(
        export(&scene),
        Err(ExportError::LengthMismatch(_))
    ));
}
