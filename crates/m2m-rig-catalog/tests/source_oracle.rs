mod common;
use m2m_rig_catalog::{build_catalog, CatalogError, HandSkeletonType, PreviewTheme, SkeletonType};
use serde_json::{json, Value};

const MANIFEST: &str = include_str!("../../../native-assets/assets/manifest.json");
const ORACLE: &str = include_str!("../data/ts-oracle.json");

fn source() -> Value {
    let mut source = serde_json::from_str(ORACLE).unwrap();
    common::project_public_oracle(&mut source);
    source
}
fn build(source: &Value) -> m2m_rig_catalog::Catalog {
    build_catalog(&source["settings"].to_string(), MANIFEST).unwrap()
}

#[test]
fn exact_all_nine_current_types_entries_variations_animations_and_preview_urls() {
    let source = source();
    let catalog = build(&source);
    assert_eq!(catalog, m2m_rig_catalog::bundled_catalog().unwrap());
    assert_eq!(
        serde_json::from_str::<Value>(include_str!("../data/settings.json")).unwrap(),
        source["settings"]
    );
    assert_eq!(json!(SkeletonType::ALL), source["skeleton_types"]);
    assert_eq!(json!(HandSkeletonType::ALL), source["hand_types"]);
    // Deserialize the actual JSON number fields into the same f64 domain;
    // JS JSON.stringify emits e.g. 0 instead of Rust JSON 0.0. No epsilon.
    let mut actual: Vec<m2m_rig_catalog::RigEntry> =
        serde_json::from_value(source["catalog"].clone()).unwrap();
    common::apply_verified_animation_corrections(&mut actual);
    assert_eq!(catalog.entries, actual);
    assert_eq!(json!(catalog.reference_models), source["reference_models"]);
    assert_eq!(json!(catalog.manifest_version), source["manifest_version"]);
    assert_eq!(
        json!(catalog.manifest_generated),
        source["manifest_generated"]
    );
    assert_eq!(catalog.entries.len(), 9);
    assert_eq!(catalog.reference_models.len(), 10);
    assert_eq!(
        catalog
            .entries
            .iter()
            .map(|rig| rig.animations.len())
            .sum::<usize>(),
        326
    );
    assert_eq!(
        catalog
            .entries
            .iter()
            .map(|rig| rig.model_variations.len())
            .sum::<usize>(),
        12
    );
    let mut previews = Vec::new();
    for rig in &catalog.entries {
        for animation in &rig.animations {
            for theme in PreviewTheme::ALL {
                previews.push(json!({
                    "skeleton_type": rig.skeleton_type,
                    "theme": theme,
                    "name": animation.name,
                    "urls": catalog.preview_urls(rig.skeleton_type, theme, &animation.name).unwrap()
                }));
            }
        }
    }
    assert_eq!(json!(previews), source["preview_urls"]);
    assert_eq!(previews.len(), 652);
    assert!(catalog.by_key("shark").is_none());
    assert_eq!(catalog.by_asset_key("shark"), catalog.by_key("fish"));
    assert!(catalog.by_key("Fish").is_none());
    assert!(catalog.by_key("error").is_none());
    assert!(catalog.by_key("none").is_none());
    assert!(catalog.rig_file_for(SkeletonType::Error).is_none());
    assert!(catalog.animations_for(SkeletonType::None).is_empty());
    assert!(catalog
        .preview_urls(SkeletonType::Human, PreviewTheme::Dark, "custom-import-1")
        .is_none());
}

#[test]
fn variation_order_fallback_and_exclusion_follow_source_rules() {
    let mut source = source();
    let rigs = source["settings"]["rigs"].as_array_mut().unwrap();
    let fox = rigs
        .iter_mut()
        .find(|rig| rig["skeleton_type"] == "fox")
        .unwrap();
    // Deliberately leave only configured dog and base. The retained panda
    // follows in original order with defaults; withheld cat is not admitted.
    let variations = fox["variations"].as_array_mut().unwrap();
    let dog = variations
        .iter()
        .find(|v| v["name"] == "dog")
        .unwrap()
        .clone();
    let base = variations
        .iter()
        .find(|v| v["name"] == "base")
        .unwrap()
        .clone();
    *variations = vec![dog, base];
    let catalog = build(&source);
    let fox = catalog.by_key("fox").unwrap();
    assert_eq!(
        fox.model_variations
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["dog", "base", "panda"]
    );
    assert_eq!(fox.model_variations[2].display_name, "Panda");
    assert_eq!(fox.model_variations[2].attribution, "");
    assert_eq!(fox.model_variations[2].license, "CC0");
    assert_eq!(fox.model_variations[2].expand_arms, 0.0);
    assert_eq!(fox.model_variations[2].pelvis_position_scale, 1.0);
}

#[test]
fn unsupported_missing_duplicate_and_forged_source_refuse() {
    let original = source();
    let mut source = original.clone();
    source["settings"]["rigs"][0]["manifest_key"] = json!("missing");
    assert_eq!(
        build_catalog(&source["settings"].to_string(), MANIFEST),
        Err(CatalogError::MissingRig("missing".into()))
    );
    let mut source = original.clone();
    source["settings"]["rigs"][0]["variations"][0]["name"] = json!("unknown");
    assert_eq!(
        build_catalog(&source["settings"].to_string(), MANIFEST),
        Err(CatalogError::MissingConfiguredVariation("unknown".into()))
    );
    let mut source = original.clone();
    source["settings"]["rigs"][1]["skeleton_type"] = json!("human");
    assert_eq!(
        build_catalog(&source["settings"].to_string(), MANIFEST),
        Err(CatalogError::DuplicateRig)
    );
    let mut source = original;
    source["settings"]["rigs"][0]["animation_preview_folder"] = json!("../outside");
    assert!(matches!(
        build_catalog(&source["settings"].to_string(), MANIFEST),
        Err(CatalogError::InvalidEntry(_))
    ));
}

#[test]
fn public_subset_retains_exact_ordered_families_and_rejects_all_withheld_ids() {
    use m2m_rig_catalog::rig_source_spec::resolve_rig_source;
    let scope = common::publication_scope();
    let catalog = m2m_rig_catalog::bundled_catalog().unwrap();
    assert_eq!(catalog.entries.len(), 9);
    for rig in &catalog.entries {
        let family = rig.skeleton_type.key();
        let actual: Vec<_> = rig.model_variations.iter().map(|v| &v.name).collect();
        assert_eq!(
            json!(actual),
            scope["retained_visible_variants"][&rig.manifest_key]
        );
        if let Some(ids) = scope["withheld"][&rig.manifest_key].as_array() {
            for id in ids {
                let id = id.as_str().unwrap();
                assert!(resolve_rig_source(&catalog, family, &format!("variant/{id}")).is_none());
            }
        }
    }
}
