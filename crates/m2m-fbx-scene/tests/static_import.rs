//! H1 generic static importer verification.
//!
//! Proves the separately named generic importer (`static_import::
//! import_static_scene`) is behaviourally equivalent to the fixture-qualified
//! `static_editor::import_fixture` for the qualified fixtures (same provenance,
//! source identity, inventory and per-node world transforms), derives the
//! SourceSpace from ACTUAL source metadata rather than a per-fixture literal,
//! refuses unsupported classes with precise typed blockers, and carries NO
//! fixture-byte gate (no `UnapprovedSource`).
use m2m_fbx_scene::static_editor::*;
use m2m_fbx_scene::static_import::import_static_scene;
use m2m_scene::{Axis, FrameRate};

const TRANSFORMED: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx");
const INSTANCED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx");
const SKINNED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
const ANIMATED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-armature-anim.fbx");
const TEXTURED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-textured.fbx");

/// The generic and fixture-qualified paths must produce identical canonical
/// artifacts for the same qualified bytes: provenance, source identity,
/// inventory and every node's world transform (bit-exact via Affine64 PartialEq).
fn assert_equivalent(generic: &StaticEditorScene, fixture: &StaticEditorScene) {
    assert_eq!(generic.node_provenance(), fixture.node_provenance());
    assert_eq!(generic.mesh_provenance(), fixture.mesh_provenance());

    let gsrc = &generic.validated().scene().source;
    let fsrc = &fixture.validated().scene().source;
    assert_eq!(gsrc.format, fsrc.format);
    assert_eq!(gsrc.version, fsrc.version);
    assert_eq!(gsrc.content_sha256, fsrc.content_sha256);
    let gs = gsrc.space.as_ref().expect("source space");
    let fs = fsrc.space.as_ref().expect("source space");
    assert_eq!(gs.right, fs.right);
    assert_eq!(gs.up, fs.up);
    assert_eq!(gs.forward, fs.forward);
    assert_eq!(gs.unit_meters, fs.unit_meters);
    assert_eq!(gs.frame_rate, fs.frame_rate);

    let (gn, fn_) = (
        &generic.validated().scene().nodes,
        &fixture.validated().scene().nodes,
    );
    assert_eq!(gn.len(), fn_.len());
    assert_eq!(
        generic.validated().scene().meshes.len(),
        fixture.validated().scene().meshes.len()
    );
    for p in generic.node_provenance() {
        assert_eq!(
            generic.validated().world(p.id),
            fixture.validated().world(p.id),
            "world transform diverged for node {}",
            p.id.index()
        );
    }
}

#[test]
fn generic_matches_fixture_transformed() {
    let g = import_static_scene(TRANSFORMED).expect("generic path admits qualified TRANSFORMED");
    let f = import_fixture(TRANSFORMED).expect("fixture path admits TRANSFORMED");
    assert_equivalent(&g, &f);
}

#[test]
fn generic_matches_fixture_instanced() {
    let g = import_static_scene(INSTANCED).expect("generic path admits qualified INSTANCED");
    let f = import_fixture(INSTANCED).expect("fixture path admits INSTANCED");
    assert_equivalent(&g, &f);
}

#[test]
fn generic_source_space_derived_from_actual_metadata() {
    // TRANSFORMED is authored right-handed +X/+Y/+Z, UnitScaleFactor 100
    // (1.0 metres/unit), 30 fps. The generic path must read these from the
    // actual evidence — not re-emit a hardcoded per-fixture literal.
    let g = import_static_scene(TRANSFORMED).unwrap();
    let space = g
        .validated()
        .scene()
        .source
        .space
        .as_ref()
        .expect("source space");
    assert_eq!(space.right, Axis::PosX);
    assert_eq!(space.up, Axis::PosY);
    assert_eq!(space.forward, Axis::PosZ);
    assert_eq!(space.unit_meters, 1.0);
    assert_eq!(
        space.frame_rate,
        Some(FrameRate {
            numerator: 30,
            denominator: 1
        })
    );
}

#[test]
fn generic_refuses_unsupported_classes_with_typed_blockers() {
    match import_static_scene(SKINNED) {
        Err(ImportError::Unsupported(u)) => {
            assert!(u.contains(&Unsupported::SkinAndAssociateSemantics));
        }
        other => panic!("expected typed skin refusal, got {other:?}"),
    }
    match import_static_scene(ANIMATED) {
        Err(ImportError::Unsupported(u)) => {
            assert!(u.contains(&Unsupported::SkinAndAssociateSemantics));
            assert!(u.contains(&Unsupported::Animation));
        }
        other => panic!("expected typed skin+animation refusal, got {other:?}"),
    }
    match import_static_scene(TEXTURED) {
        Err(ImportError::Unsupported(u)) => {
            assert!(u.contains(&Unsupported::MaterialOrTexture));
        }
        other => panic!("expected typed material refusal, got {other:?}"),
    }
}

#[test]
fn generic_has_no_fixture_byte_gate() {
    // The fixture-only path refuses unknown bytes as `UnapprovedSource`. The
    // generic path must NEVER carry that gate: empty/corrupt bytes are refused
    // by acquisition or validation instead.
    match import_static_scene(&[]) {
        Err(ImportError::UnapprovedSource) => {
            panic!("generic path must not use the fixture byte gate")
        }
        Err(_) => {}
        Ok(_) => panic!("empty bytes must not yield a scene"),
    }
    let mut corrupt = TRANSFORMED.to_vec();
    let mid = corrupt.len() / 2;
    corrupt[mid] ^= 0xFF;
    if let Err(ImportError::UnapprovedSource) = import_static_scene(&corrupt) {
        panic!("generic path must not use the fixture byte gate");
    }
}
