use m2m_document::AnimationProperty;
use m2m_ui_gtk4::{author::AuthorDraft, catalog::Assets, remix_core::PrivateClip};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn native_document_edits_sample_undo_redo_and_export_all_reference_rigs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    for rig in &assets.catalog.entries {
        let mut d = AuthorDraft::create(&assets, rig.skeleton_type, "Native_Authored_Test", 1.)
            .unwrap_or_else(|e| panic!("{}: {e}", rig.rig_display_name));
        let doc = d.document();
        let root = doc
            .bones
            .iter()
            .position(|b| b.parent_id.is_none())
            .expect("actual root");
        let id = doc.bones[root].id.clone();
        let rest = doc.rest_transforms.as_ref().unwrap()[root].position;
        let mut target = rest;
        target[0] += 0.125;
        d.upsert(&id, AnimationProperty::Position, 0., rest.to_vec(), None)
            .unwrap();
        d.upsert(&id, AnimationProperty::Position, 1., target.to_vec(), None)
            .unwrap();
        let half = d.sample(0.5).unwrap();
        assert_eq!(half.len(), 1);
        assert!((half[0].values[0] - rest[0] - 0.0625).abs() < 1e-8);
        let rev = d.document().revision;
        assert!(d.undo());
        assert!(d.document().revision > rev);
        assert!(d.redo());
        let bytes = d.export().unwrap();
        let file = PrivateClip::new(&bytes).unwrap();
        let loaded = SkinnedRig::load(&d.model, Some(file.path())).unwrap();
        assert_eq!(loaded.duration(), 1.);
        assert_eq!(loaded.joint_names.len(), d.document().bones.len());
        assert!(loaded
            .skin_matrices(0.5)
            .iter()
            .flatten()
            .all(|v| v.is_finite()));
    }
}

#[test]
fn actual_bundled_source_and_json_author_document_roundtrip() {
    use m2m_rig_catalog::{PreviewTheme, SkeletonType};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    // Independently use the real authored source catalogs; choose short clips
    // that fit the canonical document budget, not fabricated input.
    for family in [SkeletonType::Human, SkeletonType::Bird, SkeletonType::Fish] {
        let clips = assets.clips(family, PreviewTheme::Dark).unwrap();
        let clip = clips
            .iter()
            .find(|c| c.id == "Idle" || c.id == "Idle_A" || c.id == "Rest_Pose")
            .unwrap_or(&clips[0]);
        let source = std::fs::read(&clip.file).unwrap();
        let observed = SkinnedRig::animation_from_bytes(&source).unwrap().unwrap();
        let mut d = AuthorDraft::from_bundled(&assets, family, "Native Copy", &clip.id)
            .unwrap_or_else(|e| panic!("{family:?} {}: {e}", clip.id));
        assert_eq!(d.document().clip.name, "Native Copy");
        assert_eq!(
            d.document().clip.duration_seconds,
            f64::from(observed.duration).max(0.001)
        );
        let tracks = observed
            .tracks
            .values()
            .map(|n| {
                usize::from(n.rotations.is_some())
                    + usize::from(n.translations.is_some())
                    + usize::from(n.scales.is_some())
            })
            .sum::<usize>();
        assert_eq!(d.document().channels.len(), tracks);
        let before = d.document().clone();
        let bytes = d.json_bytes().unwrap();
        let reopened = AuthorDraft::from_json(&assets, &bytes).unwrap();
        assert_eq!(&before, reopened.document());
        let mut altered = before.clone();
        altered.rig.fingerprint = "wrong".into();
        assert!(AuthorDraft::from_json(&assets, &serde_json::to_vec(&altered).unwrap()).is_err());
        assert!(
            AuthorDraft::from_json(&assets, &vec![0; m2m_document::MAX_DOCUMENT_BYTES + 1])
                .is_err()
        );
        let channel = before.channels.first().unwrap();
        let t = before.clip.duration_seconds * 0.371;
        let expected = d
            .sample(t)
            .unwrap()
            .into_iter()
            .find(|v| v.bone_id == channel.bone_id && v.property == channel.property)
            .unwrap();
        d.insert_sampled_keyframe(&channel.bone_id, channel.property, t)
            .unwrap();
        assert_eq!(d.document().revision, before.revision + 1);
        let got = d
            .sample(t)
            .unwrap()
            .into_iter()
            .find(|v| v.bone_id == channel.bone_id && v.property == channel.property)
            .unwrap();
        assert!(got
            .values
            .iter()
            .zip(&expected.values)
            .all(|(a, b)| (a - b).abs() < 1e-8));
        assert!(d.undo());
        assert_eq!(d.document().channels, before.channels);
        assert!(d.redo());
    }
}

#[test]
fn sampled_keyframe_on_empty_channel_uses_exact_trusted_rest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let mut d =
        AuthorDraft::create(&assets, m2m_rig_catalog::SkeletonType::Human, "Empty", 2.).unwrap();
    let id = d.document().bones[0].id.clone();
    let q = d.document().rest_transforms.as_ref().unwrap()[0].quaternion;
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 0.7)
        .unwrap();
    let actual = d.sample(0.7).unwrap();
    assert_eq!(actual.len(), 1);
    assert!(actual[0]
        .values
        .iter()
        .zip(q)
        .all(|(a, b)| (a - b).abs() < 1e-6));
    let before = d.document().clone();
    assert!(d
        .insert_sampled_keyframe("missing", AnimationProperty::Position, 0.7)
        .is_err());
    assert_eq!(d.document(), &before);
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 1.2)
        .unwrap();
    let before = d.document().clone();
    assert!(d
        .move_timeline_keyframe(&id, AnimationProperty::Quaternion, 0.7, 1.199)
        .is_err());
    assert_eq!(d.document(), &before);
    assert_eq!(
        d.move_timeline_keyframe(&id, AnimationProperty::Quaternion, 0.7, 0.91234)
            .unwrap(),
        0.9123
    );
    assert_eq!(d.document().revision, before.revision + 1);
    assert_eq!(d.document().channels[0].keyframes[0].time_seconds, 0.9123);
}

#[test]
fn durable_authored_library_exact_id_digest_and_safe_reopen() {
    use m2m_ui_gtk4::author_library::AuthorLibrary;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("m2m-authored-test-{}-{stamp}", std::process::id()));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let lib = AuthorLibrary::open(&dir).unwrap();
    let mut d = AuthorDraft::create(
        &assets,
        m2m_rig_catalog::SkeletonType::Human,
        "Private authored",
        2.,
    )
    .unwrap();
    assert!(lib.save(&d).is_err());
    let id = d.document().bones[0].id.clone();
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 0.)
        .unwrap();
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 1.)
        .unwrap();
    // Exact installed Rust full-duration export contract refuses a missing
    // duration endpoint; preserve that refusal instead of inventing a key.
    assert!(lib.save(&d).is_err());
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 2.)
        .unwrap();
    use m2m_persistence::Repository;
    let repo = Repository::open(&dir).unwrap();
    let empty = repo.snapshot().unwrap();
    assert!(lib
        .save_with_catalog(&d, |_| Err("injected live insertion failure".into()))
        .unwrap_err()
        .contains("saved bytes restored"));
    let compensated = repo.snapshot().unwrap();
    assert_eq!(compensated.current_bytes(), empty.current_bytes());
    assert_eq!(compensated.token.revision, empty.token.revision + 2);
    let first = lib.save(&d).unwrap();
    d.bind_saved(first.id.clone(), first.digest.clone());
    assert_eq!(lib.save(&d).unwrap().id, first.id);
    assert_eq!(lib.list().unwrap().len(), 1);
    let reopened = AuthorLibrary::open(&dir).unwrap();
    assert_eq!(
        reopened
            .get(&first.id, &first.digest)
            .unwrap()
            .open(&assets)
            .unwrap()
            .document(),
        d.document()
    );
    assert!(reopened.delete(&first.id, "stale").is_err());
    assert!(reopened
        .delete("assets/human/animations/idle.glb", &first.digest)
        .is_err());
    assert_eq!(reopened.list().unwrap().len(), 1);
    let p = dir.join("authored-library.v1");
    let before = std::fs::read(&p).unwrap();
    std::fs::write(&p, b"{}").unwrap();
    assert!(reopened.get(&first.id, &first.digest).is_err());
    assert!(reopened.delete(&first.id, &first.digest).is_err());
    std::fs::write(&p, before).unwrap();
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 1.5)
        .unwrap();
    let prior = repo.snapshot().unwrap();
    assert!(reopened
        .save_with_catalog(&d, |_| Err("injected replacement failure".into()))
        .is_err());
    assert_eq!(
        repo.snapshot().unwrap().current_bytes(),
        prior.current_bytes()
    );
    assert_eq!(
        reopened.get(&first.id, &first.digest).unwrap().digest,
        first.digest
    );
    let updated = reopened.save(&d).unwrap();
    assert_eq!(updated.id, first.id);
    assert_ne!(updated.digest, first.digest);
    assert!(reopened.delete(&first.id, &first.digest).is_err());
    let prior = repo.snapshot().unwrap();
    assert!(reopened
        .delete_with_catalog(&updated.id, &updated.digest, |_| Err(
            "injected live delete failure".into()
        ))
        .is_err());
    assert_eq!(
        repo.snapshot().unwrap().current_bytes(),
        prior.current_bytes()
    );
    // An intervening independent writer must never be overwritten by rollback.
    let mut competing = d.clone();
    competing.bind_saved(updated.id.clone(), updated.digest.clone());
    competing
        .insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 1.75)
        .unwrap();
    let mut completed = None;
    let conflict = reopened
        .delete_with_catalog(&updated.id, &updated.digest, |_| {
            // Restore the exact prior bytes at a genuinely newer token. This is
            // independent of our pending deletion and cannot be compensated.
            let after_delete = repo.snapshot().unwrap();
            repo.replace(&after_delete.token, prior.current_bytes())
                .unwrap();
            completed = Some(reopened.save(&competing)?);
            Err("intervening writer".into())
        })
        .unwrap_err();
    assert!(conflict.contains("exact compensation refused"));
    let latest = completed.unwrap();
    assert_eq!(
        reopened.get(&latest.id, &latest.digest).unwrap().digest,
        latest.digest
    );
    reopened.delete(&latest.id, &latest.digest).unwrap();
    assert!(lib.list().unwrap().is_empty());
}

#[test]
fn installed_retained_revision_history_is_distinct_from_edit_undo() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let mut d =
        AuthorDraft::create(&assets, m2m_rig_catalog::SkeletonType::Human, "History", 2.).unwrap();
    let id = d.document().bones[0].id.clone();
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 0.)
        .unwrap();
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 2.)
        .unwrap();
    let prior = d.document().clone();
    assert!(d.undo());
    assert!(d.redo());
    assert_eq!(d.retained_document(prior.revision), Some(prior.clone()));
    d.insert_sampled_keyframe(&id, AnimationProperty::Quaternion, 1.)
        .unwrap();
    assert!(!d.can_redo());
    let latest = d.document().revision;
    assert!(d.restore_retained(prior.revision).is_ok());
    assert_eq!(d.document().revision, latest + 1);
    assert_eq!(d.document().channels, prior.channels);
    assert!(!d.can_undo() && !d.can_redo());
    for _ in 0..35 {
        d.replace_document(d.document().clone()).unwrap();
    }
    let revisions = d.retained_revisions();
    assert_eq!(
        revisions.len(),
        m2m_document::document_history_plan::HISTORY_VISIBLE
    );
    assert_eq!(revisions.last(), Some(&d.document().revision));
    assert!(d.retained_document(prior.revision).is_none());
    let before = d.document().clone();
    assert!(d.restore_retained(prior.revision).is_err());
    assert_eq!(d.document(), &before);
}
