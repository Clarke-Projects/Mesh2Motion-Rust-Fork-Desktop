//! ASCII source acquisition (M2M-035-R1 Route 1 — unified bounded acquisition).
//!
//! Before Route 1 the binary-only walkers returned an empty associate fact map
//! and `None` source metadata for ASCII input, so ASCII FBX silently lost every
//! TransformAssociateModel matrix (proven in ASCII_TWIN_BEHAVIOR_RESULTS.md).
//! Route 1 acquires the same authoritative raw facts from the pinned bounded
//! `fbx_rs::syntax::parse` layer. These tests prove the ASCII path is lossless
//! against the qualified binary ground truth — exact authored matrix bits and
//! source metadata — and that the acquired facts survive an export round-trip.
use fbx::export::{export, from_loader_scene};
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = if name == "ordinary" {
        root.join("tests/fixtures/fixture-oracle-bind.fbx")
    } else {
        root.join("tests/fixtures")
            .join(format!("{name}.fbx"))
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

/// The ASCII twin must acquire the SAME associate facts as the binary source it
/// was transliterated from: identical cluster inventory, source identity and
/// byte-exact raw matrices. No silent loss, no coercion.
#[test]
fn ascii_twin_acquires_associate_facts_losslessly() {
    let binary = fbx::load(&fixture("ordinary")).unwrap();
    let ascii = fbx::load(&fixture("fixture-ascii-bind-twin")).unwrap();

    let binary_matrices = matrices(&binary);
    let ascii_matrices = matrices(&ascii);
    assert_eq!(
        binary_matrices.len(),
        2,
        "binary ground truth must carry 2 associate clusters"
    );
    assert_eq!(
        ascii_matrices.len(),
        binary_matrices.len(),
        "ASCII acquisition must surface every associate cluster the binary path found"
    );
    for (bone, id, m) in &binary_matrices {
        let a = ascii_matrices
            .iter()
            .find(|r| &r.0 == bone)
            .unwrap_or_else(|| panic!("ASCII twin lost cluster {bone}"));
        assert_eq!(&a.1, id, "cluster {bone} source identity must survive");
        assert_eq!(
            &a.2, m,
            "cluster {bone} raw associate matrix must be byte-exact through ASCII acquisition"
        );
    }
}

/// The ASCII path must read the real `GlobalSettings` axis/unit metadata, not
/// fall back to reference defaults (which would make associate pairing refuse
/// or mis-scale). Acquired metadata must equal the binary source's exactly.
#[test]
fn ascii_twin_source_metadata_matches_binary_exactly() {
    let binary = fbx::load(&fixture("ordinary")).unwrap();
    let ascii = fbx::load(&fixture("fixture-ascii-bind-twin")).unwrap();

    let bm = binary
        .source_metadata
        .as_ref()
        .expect("binary source metadata");
    let am = ascii
        .source_metadata
        .as_ref()
        .expect("ASCII source metadata must be acquired, not defaulted");
    assert_eq!(bm.up_axis, am.up_axis);
    assert_eq!(bm.up_axis_sign, am.up_axis_sign);
    assert_eq!(bm.front_axis, am.front_axis);
    assert_eq!(bm.front_axis_sign, am.front_axis_sign);
    assert_eq!(bm.coord_axis, am.coord_axis);
    assert_eq!(bm.coord_axis_sign, am.coord_axis_sign);
    assert_eq!(bm.time_mode, am.time_mode);
    assert_eq!(
        bm.custom_frame_rate.to_bits(),
        am.custom_frame_rate.to_bits()
    );
    assert_eq!(
        bm.unit_scale_factor.to_bits(),
        am.unit_scale_factor.to_bits()
    );
}

/// End-to-end losslessness: ASCII load -> DTO -> binary export -> reimport must
/// preserve the associate matrices byte-exactly (the exporter re-emits the
/// acquired raw facts verbatim).
#[test]
fn ascii_acquired_facts_survive_export_roundtrip() {
    let ascii = fbx::load(&fixture("fixture-ascii-bind-twin")).unwrap();
    let before = matrices(&ascii);
    assert!(!before.is_empty(), "ASCII twin must carry associate facts");
    let dto = from_loader_scene(&ascii).unwrap();
    let out = export(&dto).unwrap();
    let got = fbx::load(&out).unwrap();
    let after = matrices(&got);
    for (bone, _, m) in &before {
        assert_eq!(
            after.iter().find(|r| &r.0 == bone).map(|r| &r.2),
            Some(m),
            "round-trip must preserve cluster {bone} matrix"
        );
    }
}
