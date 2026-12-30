use m2m_remix::{
    boundary::BoundSource,
    source_digest::display_source_digest,
    source_manifest::{ManifestError, SourceManifest, HUMAN_SOURCE_COUNT},
    Property, SourceClip, TrackMode,
};
use serde::Deserialize;
use std::{fs, path::Path};
#[derive(Deserialize)]
struct Corpus {
    selected: Vec<Source>,
}
#[derive(Deserialize)]
struct Source {
    entry_id: String,
    entry_name: String,
    clip: SourceClip,
}
fn sources() -> Vec<BoundSource> {
    let c: Corpus =
        serde_json::from_str(include_str!("fixtures/composer-real-sources.json")).unwrap();
    c.selected
        .into_iter()
        .map(|s| BoundSource {
            entry_id: s.entry_id,
            entry_name: s.entry_name,
            display_clip: s.clip,
        })
        .collect()
}
fn manifest() -> SourceManifest {
    serde_json::from_str(include_str!("fixtures/composer-source-manifest.json")).unwrap()
}
fn asset(path: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets")
            .join(path),
    )
    .unwrap()
}

#[test]
fn all_234_actual_pinned_asset_bytes_and_base_identity_verified() {
    let m = manifest();
    m.validate().unwrap();
    assert_eq!(m.entries.len(), HUMAN_SOURCE_COUNT);
    m.verify_bundle_identity(&asset(&m.model_file), &asset("assets/manifest.json"))
        .unwrap();
    for row in &m.entries {
        m.verify_asset(row, &asset(&row.entry_id)).unwrap();
    }
    let row = &m.entries[0];
    assert_eq!(
        m.verify_asset(row, b"<!doctype html>"),
        Err(ManifestError::AssetMismatch)
    );
    let mut raw = asset(&row.entry_id);
    raw[20] ^= 1;
    assert_eq!(m.verify_asset(row, &raw), Err(ManifestError::AssetMismatch));
    assert_eq!(
        m.verify_bundle_identity(b"glTFwrong", &asset("assets/manifest.json")),
        Err(ManifestError::AssetMismatch)
    );
}
#[test]
fn actual_qualified_sources_match_independent_js_canonical_digest_rows() {
    let m = manifest();
    for s in sources() {
        let row = m.qualify_source(&s).unwrap();
        assert_eq!(row.entry_id, s.entry_id);
        assert_eq!(
            row.display_sha256,
            display_source_digest(&s, &m.rig).unwrap()
        );
        assert_eq!(row.display_tracks, s.display_clip.tracks.len());
    }
}

#[test]
fn digest_is_ordered_bound_to_ids_metadata_modes_and_exact_float32_values() {
    let m = manifest();
    let s = sources().remove(0);
    let digest = display_source_digest(&s, &m.rig).unwrap();
    let mut changed = s.clone();
    changed.display_clip.tracks.swap(0, 1);
    assert_ne!(display_source_digest(&changed, &m.rig).unwrap(), digest);
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::DisplayDigestMismatch)
    ));
    let mut changed = s.clone();
    changed.entry_name.push('X');
    assert_ne!(display_source_digest(&changed, &m.rig).unwrap(), digest);
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::SourceIdentityMismatch)
    ));
    changed = s.clone();
    changed.entry_id = "custom-import-1".into();
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::UnknownSource)
    ));
    changed = s.clone();
    changed.display_clip.rig.rest[2].position[0] += 0.01;
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::Digest(_))
    ));
    changed = s.clone();
    let position = changed
        .display_clip
        .tracks
        .iter_mut()
        .find(|t| t.property == Property::Position)
        .unwrap();
    let original = position.values[0];
    position.values[0] = f32::from_bits(original.to_bits() + 1);
    assert_ne!(display_source_digest(&changed, &m.rig).unwrap(), digest);
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::DisplayDigestMismatch)
    ));
    changed = s.clone();
    let position = changed
        .display_clip
        .tracks
        .iter_mut()
        .find(|t| t.property == Property::Position)
        .unwrap();
    position.mode = if position.mode == TrackMode::Step {
        TrackMode::Linear
    } else {
        TrackMode::Step
    };
    assert!(matches!(
        m.qualify_source(&changed),
        Err(ManifestError::DisplayDigestMismatch)
    ));
}

#[test]
fn signed_zero_canonical_wire_semantics_and_path_duplicate_manifest_refusals() {
    let m = manifest();
    let mut pos = sources().remove(0);
    let v = pos
        .display_clip
        .tracks
        .iter_mut()
        .flat_map(|t| t.values.iter_mut())
        .find(|v| **v == 0.0)
        .unwrap();
    *v = 0.0;
    let mut neg = pos.clone();
    let v = neg
        .display_clip
        .tracks
        .iter_mut()
        .flat_map(|t| t.values.iter_mut())
        .find(|v| **v == 0.0)
        .unwrap();
    *v = -0.0;
    assert_eq!(
        display_source_digest(&pos, &m.rig).unwrap(),
        display_source_digest(&neg, &m.rig).unwrap()
    );
    assert!(m.qualify_source(&pos).is_ok() && m.qualify_source(&neg).is_ok());
    let mut changed = manifest();
    changed.entries[1].entry_id = changed.entries[0].entry_id.clone();
    assert_eq!(changed.validate(), Err(ManifestError::InvalidManifest));
    let mut changed = manifest();
    changed.entries[0].entry_id = "assets/human/animations/../secret.glb".into();
    assert_eq!(changed.validate(), Err(ManifestError::InvalidManifest));
    let mut changed = manifest();
    changed.entries[0].raw_animation_index = 1;
    assert_eq!(changed.validate(), Err(ManifestError::InvalidManifest));
    let mut malformed: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/composer-source-manifest.json")).unwrap();
    malformed["entry_claim"] = serde_json::json!("untrusted");
    assert!(serde_json::from_value::<SourceManifest>(malformed).is_err());
}
