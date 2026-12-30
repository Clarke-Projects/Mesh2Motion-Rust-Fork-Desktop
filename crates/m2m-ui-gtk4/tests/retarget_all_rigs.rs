use m2m_rig_catalog::PreviewTheme;
use m2m_ui_gtk4::{
    catalog::Assets,
    retarget::{qualified_source, NativeRetarget},
};
use std::{collections::HashMap, path::Path};
#[test]
fn actual_nine_source_direct_tracks_and_reloaded_export() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let mut count = 0;
    for entry in &assets.catalog.entries {
        let family = entry.skeleton_type;
        let model = assets.path(&entry.model_file).unwrap();
        let clips = assets.clips(family, PreviewTheme::Dark).unwrap();
        let clip = clips.iter().find(|c| c.id == "Bow").unwrap_or(&clips[0]);
        let (_, source) = qualified_source(&assets, family, clip)
            .unwrap_or_else(|e| panic!("{family:?} source {e}"));
        let target = NativeRetarget::open_selected_family(
            &assets,
            std::slice::from_ref(&model),
            clip,
            family,
        )
        .unwrap_or_else(|e| panic!("{family:?} target {e}"));
        assert_eq!(
            target.mapping.report.pairs.len(),
            target.source_bones.len(),
            "{family:?} map"
        );
        let baked = target
            .bake(&assets, clip)
            .unwrap_or_else(|e| panic!("{family:?} bake {e}"));
        let source_names = source
            .rig
            .bones
            .iter()
            .map(|b| (b.id.as_str(), b.display_name.as_str()))
            .collect::<HashMap<_, _>>();
        let target_names = target
            .trusted
            .bones
            .iter()
            .map(|b| (b.id.as_str(), b.display_name.as_str()))
            .collect::<HashMap<_, _>>();
        assert_eq!(
            source.tracks.len(),
            baked.clip.tracks.len(),
            "{family:?} direct track count"
        );
        for (src, dst) in source.tracks.iter().zip(&baked.clip.tracks) {
            assert_eq!(
                source_names[src.bone_id.as_str()],
                target_names[dst.bone_id.as_str()],
                "{family:?} name"
            );
            assert_eq!(
                src.times.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                dst.times.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "{family:?} time"
            );
            assert_eq!(
                src.values.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                dst.values.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "{family:?} values"
            );
        }
        let bytes = target
            .export(&baked)
            .unwrap_or_else(|e| panic!("{family:?} export {e}"));
        assert_eq!(
            m2m_glb::parse_glb(&bytes).unwrap().json()["animations"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(baked
            .sample(baked.clip.duration_seconds / 2.)
            .unwrap()
            .iter()
            .all(|v| v.values.iter().all(|x| x.is_finite())));
        count += 1;
        println!(
            "{family:?}: {} bones, {} exact tracks",
            target.trusted.bones.len(),
            baked.clip.tracks.len()
        );
    }
    assert_eq!(count, 9);
}

#[test]
fn actual_human_anchor_suggestions_are_reviewable_and_atomic() {
    use m2m_rig_catalog::SkeletonType;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let target = assets.path("assets/human/variations/base.glb").unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
    let mut owner = NativeRetarget::open(&assets, &target, clip).unwrap();
    assert!(owner.chain_suggestions().unwrap().is_empty());
    let initial = owner.mapping_review().unwrap();
    assert!(initial.ancestry.is_empty());
    assert!(initial.reused_sources.is_empty());
    assert_eq!(initial.unmapped_targets, 0);
    let auto = owner.mapping.clone();
    let auto_profile = owner.mapping_profile().unwrap();
    owner.clear_pairs();
    owner.apply_mapping_profile(&auto_profile).unwrap();
    assert_eq!(owner.mapping, auto, "automatic kind/proof preserved");
    owner.clear_pairs();
    for name in ["clavicle_l", "hand_l"] {
        let t = owner
            .trusted
            .bones
            .iter()
            .position(|b| b.display_name == name)
            .unwrap();
        let s = owner
            .source_bones
            .iter()
            .position(|b| b.display_name == name)
            .unwrap();
        owner.set_pair(t as u32, s as u32).unwrap();
    }
    let suggested = owner.chain_suggestions().unwrap();
    assert_eq!(suggested.len(), 2);
    for proposal in &suggested {
        assert_eq!(
            owner.trusted.bones[proposal.target].display_name,
            owner.source_bones[proposal.source].display_name
        );
        assert!(["upperarm_l", "lowerarm_l"]
            .contains(&owner.source_bones[proposal.source].display_name.as_str()));
    }
    assert_eq!(owner.mapping.report.pairs.len(), 2);
    owner.accept_chain_suggestions(&suggested).unwrap();
    assert_eq!(owner.mapping.report.pairs.len(), 4);
    let after = owner.mapping.report.clone();
    assert!(owner.accept_chain_suggestions(&suggested).is_err());
    assert_eq!(owner.mapping.report, after);
    let target_hand = owner
        .trusted
        .bones
        .iter()
        .position(|b| b.display_name == "hand_l")
        .unwrap();
    let source_foot = owner
        .source_bones
        .iter()
        .position(|b| b.display_name == "foot_l")
        .unwrap();
    owner
        .set_pair(target_hand as u32, source_foot as u32)
        .unwrap();
    let map_before = owner.mapping.report.clone();
    let review = owner.mapping_review().unwrap();
    assert!(review
        .ancestry
        .iter()
        .any(|r| r.target == target_hand && r.source == source_foot));
    assert_eq!(owner.mapping.report, map_before, "review is read only");
    let custom = owner.mapping.clone();
    let bytes = owner.mapping_profile().unwrap();
    let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    invalid["target_fingerprint"] = serde_json::json!("wrong");
    assert!(owner
        .apply_mapping_profile(&serde_json::to_vec(&invalid).unwrap())
        .is_err());
    assert_eq!(owner.mapping, custom);
    let mut forged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    forged["kind"] = serde_json::json!("mesh2motion");
    assert!(owner
        .apply_mapping_profile(&serde_json::to_vec(&forged).unwrap())
        .is_err());
    assert_eq!(owner.mapping, custom);
    let mut duplicate: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let row = duplicate["pairs"][0].clone();
    duplicate["pairs"].as_array_mut().unwrap().push(row);
    assert!(owner
        .apply_mapping_profile(&serde_json::to_vec(&duplicate).unwrap())
        .is_err());
    assert_eq!(owner.mapping, custom);
    owner.clear_pairs();
    owner.apply_mapping_profile(&bytes).unwrap();
    assert_eq!(
        owner.mapping, custom,
        "custom pairing, type and unmatched target restored"
    );
}

