mod common;
use m2m_rig_catalog::{bundled_catalog, shipped_static_catalog, NativeModelError, SkeletonType};
use serde_json::{json, Value};

const ORACLE: &str = include_str!("../data/ts-oracle.json");

#[test]
fn one_immutable_static_owner_and_exact_snapshot_without_live_state() {
    let first = shipped_static_catalog().unwrap();
    let second = shipped_static_catalog().unwrap();
    assert!(std::ptr::eq(first, second));
    assert_eq!(*first, bundled_catalog().unwrap());
    let mut source: Value = serde_json::from_str(ORACLE).unwrap();
    common::project_public_oracle(&mut source);
    let snapshot = json!(first.static_snapshot());
    assert_eq!(snapshot["schema"], "m2m-static-rig-catalog/v1");
    assert_eq!(snapshot["manifest_version"], source["manifest_version"]);
    assert_eq!(snapshot["manifest_generated"], source["manifest_generated"]);
    assert_eq!(snapshot["skeleton_types"], source["skeleton_types"]);
    assert_eq!(snapshot["hand_types"], source["hand_types"]);
    assert_eq!(snapshot["reference_models"], source["reference_models"]);
    let mut expected: Vec<m2m_rig_catalog::RigEntry> =
        serde_json::from_value(source["catalog"].clone()).unwrap();
    common::apply_verified_animation_corrections(&mut expected);
    let actual: Vec<m2m_rig_catalog::RigEntry> =
        serde_json::from_value(snapshot["entries"].clone()).unwrap();
    assert_eq!(actual, expected);
    let keys = snapshot
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 7);
    for unavailable in [
        "active_rig",
        "fingerprint",
        "bones",
        "selection",
        "supported_rigs",
    ] {
        assert!(snapshot.get(unavailable).is_none());
    }
}

#[test]
fn exact_native_family_and_physical_asset_lookup_without_aliases() {
    let catalog = shipped_static_catalog().unwrap();
    for rig in &catalog.entries {
        let wire = catalog
            .native_model_for_family(rig.skeleton_type.key())
            .unwrap();
        let physical = catalog.native_model_for_asset(&rig.manifest_key).unwrap();
        assert_eq!(wire, physical);
        assert_eq!(wire.family, rig.skeleton_type);
        assert_eq!(wire.model_file, rig.model_file);
        assert_eq!(
            wire.relative_to_assets,
            rig.model_file.strip_prefix("assets/").unwrap()
        );
    }
    let fish = catalog.native_model_for_family("fish").unwrap();
    assert_eq!(fish.family, SkeletonType::Fish);
    assert_eq!(fish.asset_id, "shark");
    assert_eq!(fish.model_file, "assets/shark/model.glb");
    assert_eq!(
        catalog.native_model_for_family("shark"),
        Err(NativeModelError::UnknownFamily)
    );
    assert_eq!(
        catalog.native_model_for_asset("fish"),
        Err(NativeModelError::UnknownAsset)
    );
    for invalid in [
        "",
        "Fish",
        "../human",
        "unknown",
        "none",
        "error",
        "human-a-pose",
    ] {
        assert_eq!(
            catalog.native_model_for_family(invalid),
            Err(NativeModelError::UnknownFamily)
        );
        assert_eq!(
            catalog.native_model_for_asset(invalid),
            Err(NativeModelError::UnknownAsset)
        );
    }
}

#[test]
fn rejects_forged_native_model_paths_but_preserves_exact_nested_path() {
    let mut catalog = bundled_catalog().unwrap();
    for invalid in [
        "../secret.glb",
        "assets/fox/model.glb",
        "assets/human/../secret.glb",
        "assets/human/model.fbx",
        "/assets/human/model.glb",
    ] {
        catalog.entries[0].model_file = invalid.into();
        assert_eq!(
            catalog.native_model_for_family("human"),
            Err(NativeModelError::InvalidModelPath)
        );
    }
    // A documented future source path is not synthesized back to model.glb.
    // Actual packaging/renderer qualification remains its own separate gate.
    catalog.entries[0].model_file = "assets/human/revised/model-v2.glb".into();
    assert_eq!(
        catalog
            .native_model_for_family("human")
            .unwrap()
            .relative_to_assets,
        "human/revised/model-v2.glb"
    );
}

#[test]
fn static_rig_summary_projection_matches_existing_engine_catalog_shape() {
    let catalog = shipped_static_catalog().unwrap();
    assert_eq!(
        catalog.family_keys().collect::<Vec<_>>(),
        ["human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "fish", "horse"]
    );
    let source: Value = serde_json::from_str(ORACLE).unwrap();
    let expected: Vec<_> = source["catalog"].as_array().unwrap().iter().map(|rig| json!({
        "key": rig["skeleton_type"],
        "display_name": rig["rig_display_name"],
        "model_asset": rig["model_file"],
        "rig_asset": rig["rig_file"],
        "animation_assets": rig["animations"].as_array().unwrap().iter().map(|animation| animation["file"].clone()).collect::<Vec<_>>()
    })).collect();
    assert_eq!(
        json!(catalog.static_rig_summaries().collect::<Vec<_>>()),
        json!(expected)
    );
}
