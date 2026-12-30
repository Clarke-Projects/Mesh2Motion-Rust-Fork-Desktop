use m2m_rig_catalog::PreviewTheme;
use m2m_ui_gtk4::{catalog::Assets, poster::decode};
use std::path::Path;
#[test]
fn authoritative_catalog_and_real_webp_for_every_bundled_clip() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).expect("exact shipped asset root");
    assert_eq!(assets.catalog.entries.len(), 9);
    let mut total = 0;
    for rig in &assets.catalog.entries {
        let dark = assets.clips(rig.skeleton_type, PreviewTheme::Dark).unwrap();
        let light = assets
            .clips(rig.skeleton_type, PreviewTheme::Light)
            .unwrap();
        assert_eq!(dark.len(), light.len());
        total += dark.len();
        for clip in dark.iter().chain(&light) {
            let (w, h, pixels) = decode(&std::fs::read(&clip.poster).unwrap()).unwrap();
            assert!(w > 0 && h > 0);
            assert_eq!(pixels.len(), w as usize * h as usize * 4);
        }
    }
    assert_eq!(total, 326);
    assert!(assets.path("../outside").is_err());
    assert!(decode(b"not webp").is_err());
}

#[test]
fn curated_humanoids_admit_only_selected_models_with_exact_assets() {
    use m2m_ui_gtk4::display_adjustment::sha;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).expect("curated licensed asset root");
    let original = m2m_rig_catalog::bundled_catalog().unwrap();
    let scope: serde_json::Value = serde_json::from_str(include_str!(
        "../../m2m-rig-catalog/data/public-catalog-scope.json"
    ))
    .unwrap();
    let local: serde_json::Value = serde_json::from_str(include_str!(
        "../../m2m-rig-catalog/data/curated-humanoid-catalog.json"
    ))
    .unwrap();
    assert_eq!(
        local["source_manifest_sha256"],
        scope["original_manifest_sha256"]
    );
    assert_eq!(
        local["source_settings_sha256"],
        scope["original_settings_sha256"]
    );
    let restored = local["restored"].as_array().unwrap();
    assert_eq!(restored.len(), 2);
    let mut native_count = 0;
    for rig in &assets.catalog.entries {
        native_count += rig.model_variations.len();
        let key = &rig.manifest_key;
        let ids: Vec<_> = rig.model_variations.iter().map(|v| &v.name).collect();
        let expected = if key == "human" {
            serde_json::json!([
                "mannequin-split-face",
                "mannequin-female",
                "zombie",
                "sintel",
                "bunny",
            ])
        } else {
            scope["retained_visible_variants"][key].clone()
        };
        assert_eq!(serde_json::json!(ids), expected);
        if key != "human" {
            assert_eq!(rig, original.by_skeleton_type(rig.skeleton_type).unwrap());
        }
        if let Some(denied) = scope["withheld"][key].as_array() {
            for id in denied {
                let id = id.as_str().unwrap();
                // Historical base projection remains distinct from the audited native curated overlay.
                assert!(!original
                    .by_skeleton_type(rig.skeleton_type)
                    .unwrap()
                    .model_variations
                    .iter()
                    .any(|v| v.name == id));
                if key == "human" && restored.iter().any(|row| row["settings"]["name"] == id) {
                    continue;
                }
                assert!(!root
                    .join(format!("assets/{key}/variations/{id}.glb"))
                    .exists());
                assert!(!root
                    .join(format!("variation-previews/{key}/{id}.png"))
                    .exists());
            }
        }
    }
    assert_eq!(native_count, 14);
    let human = assets.rig(m2m_rig_catalog::SkeletonType::Human);
    for row in restored {
        let id = row["settings"]["name"].as_str().unwrap();
        let v = human
            .model_variations
            .iter()
            .find(|v| v.name == id)
            .unwrap();
        let model = std::fs::read(assets.path(&v.model_file).unwrap()).unwrap();
        let preview = std::fs::read(assets.path(&v.preview_image).unwrap()).unwrap();
        assert_eq!(sha(&model), row["model_sha256"]);
        assert_eq!(
            sha(&preview),
            row["preview_sha256"]
        );
        assert_eq!(v.license, row["settings"]["license"]);
        assert_eq!(v.attribution, row["settings"]["attribution"]);
        assert_eq!(
            v.expand_arms,
            row["original_settings"]["expand_arms"]
                .as_f64()
                .unwrap_or(0.0)
        );
        assert_eq!(
            v.pelvis_position_scale,
            row["original_settings"]["pelvis_position_scale"]
                .as_f64()
                .unwrap_or(1.0)
        );
        assert_eq!(row["publication"].as_str().unwrap(), "CC BY 4.0; redistribution requires attribution and modification notice");
    }
    for id in ["sophia", "jay"] {
        assert!(!human.model_variations.iter().any(|v| v.name == id));
        assert!(!root
            .join(format!("assets/human/variations/{id}.glb"))
            .exists());
        assert!(!root
            .join(format!("variation-previews/human/{id}.png"))
            .exists());
    }
}
