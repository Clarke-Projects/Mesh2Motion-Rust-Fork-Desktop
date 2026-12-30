//! Independent source-bound TransformAssociateModel preservation/refusal.
use fbx::export::{export, from_loader_scene, ExportError};
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = if name == "ordinary" {
        root.join("tests/fixtures/fixture-oracle-bind.fbx")
    } else {
        root.join("tests/fixtures")
            .join(format!("fixture-associate-{name}.fbx"))
    };
    std::fs::read(path).unwrap()
}
fn matrices(scene: &fbx::Scene) -> Vec<(String, Option<i64>, Option<[u64; 16]>)> {
    scene
        .meshes
        .iter()
        .filter_map(|m| m.skin.as_ref())
        .flat_map(|s| &s.clusters)
        .map(|c| {
            (
                c.bone_name.clone(),
                c.source_id,
                c.transform_associate_model
                    .as_ref()
                    .map(|m| m.values.map(f64::to_bits)),
            )
        })
        .collect()
}
#[test]
fn exact_raw_matrix_presence_values_and_cluster_identity_survive() {
    for name in ["ordinary", "absent", "matrix-mutated"] {
        let source = fbx::load(&fixture(name)).unwrap();
        let original = matrices(&source);
        assert_eq!(original.len(), 2);
        let root = original.iter().find(|r| r.0 == "Root").unwrap();
        let child = original.iter().find(|r| r.0 == "Child").unwrap();
        assert_eq!(root.1, Some(979982577));
        assert_eq!(child.1, Some(434915850));
        let expected = [
            1., 0., 0., 0., 0., 0., -1., 0., 0., 1., 0., 0., 3., 1., -2., 1.,
        ]
        .map(f64::to_bits);
        if name == "absent" {
            assert!(root.2.is_none() && child.2.is_none());
        } else {
            assert_eq!(root.2, Some(expected));
            let mut c = expected;
            if name == "matrix-mutated" {
                c[12] = 23f64.to_bits();
                c[13] = (-7f64).to_bits();
                c[14] = 11f64.to_bits();
            }
            assert_eq!(child.2, Some(c));
        }
        let dto = from_loader_scene(&source).unwrap();
        let got = fbx::load(&export(&dto).unwrap()).unwrap();
        let roundtrip = matrices(&got);
        // Output object IDs are assigned anew by the FBX writer. Identity is
        // retained within the DTO and raw matrix is paired with the right
        // emitted cluster/bone by that source identity, never by order alone.
        for (bone, _, matrix) in original {
            assert_eq!(roundtrip.iter().find(|r| r.0 == bone).unwrap().2, matrix);
        }
    }
}
#[test]
fn malformed_matrix_and_unqualified_association_fail_preparse() {
    for name in ["short-matrix", "nonfinite-matrix", "duplicate-matrix"] {
        assert!(
            matches!(fbx::load(&fixture(name)), Err(fbx::FbxError::Malformed(_))),
            "{name}"
        );
    }
    for name in [
        "explicit-mode-additive",
        "explicit-linkmode-additive",
        "explicit-mode-normalize",
        "associate-child",
        "extra-model-link",
    ] {
        assert!(
            matches!(
                fbx::load(&fixture(name)),
                Err(fbx::FbxError::UnsupportedClusterAssociation {
                    cluster: 434915850,
                    ..
                })
            ),
            "{name}"
        );
    }
}
#[test]
fn direct_export_dto_cannot_fabricate_provenance_or_change_raw_frame() {
    let source = fbx::load(&fixture("ordinary")).unwrap();
    let mut dto = from_loader_scene(&source).unwrap();
    dto.meshes[0].clusters[0].source_id = None;
    assert!(matches!(
        export(&dto),
        Err(ExportError::UnsupportedAssociateModel { .. })
    ));
    let mut dto = from_loader_scene(&source).unwrap();
    dto.source_metadata.as_mut().unwrap().unit_scale_factor = 17.;
    assert!(matches!(
        export(&dto),
        Err(ExportError::UnsupportedAssociateModel { .. })
    ));
    let mut dto = from_loader_scene(&source).unwrap();
    dto.source_metadata.as_mut().unwrap().unit_scale_factor = f64::NAN;
    dto.meshes[0].clusters[0]
        .transform_associate_model
        .as_mut()
        .unwrap()
        .source_unit_scale_factor = f64::NAN;
    assert!(matches!(
        export(&dto),
        Err(ExportError::UnsupportedAssociateModel { .. })
    ));
    let mut dto = from_loader_scene(&source).unwrap();
    dto.meshes[0].clusters[1].source_id = dto.meshes[0].clusters[0].source_id;
    assert!(matches!(
        export(&dto),
        Err(ExportError::UnsupportedAssociateModel { .. })
    ));
    let mut dto = from_loader_scene(&source).unwrap();
    dto.meshes[0].clusters[0]
        .transform_associate_model
        .as_mut()
        .unwrap()
        .values[0] = f64::NAN;
    assert!(matches!(export(&dto), Err(ExportError::NonFinite(_))));
}

#[test]
fn existing_ordinary_animated_fixture_retains_raw_associate_and_clip_inventory() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fixture-armature-anim.fbx");
    let original = fbx::load(&std::fs::read(path).unwrap()).unwrap();
    let roundtrip = fbx::load(&export(&from_loader_scene(&original).unwrap()).unwrap()).unwrap();
    let matrices_before = matrices(&original);
    let matrices_after = matrices(&roundtrip);
    assert!(matrices_before.iter().all(|row| row.2.is_some()));
    for (bone, _, matrix) in matrices_before {
        assert_eq!(
            matrices_after.iter().find(|r| r.0 == bone).unwrap().2,
            matrix
        );
    }
    assert_eq!(roundtrip.clips.len(), original.clips.len());
}
