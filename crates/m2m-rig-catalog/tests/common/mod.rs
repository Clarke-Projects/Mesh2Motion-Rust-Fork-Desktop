//! Test-only corrections for the frozen reference. Original evidence is immutable.
use m2m_rig_catalog::RigEntry;
use serde::Deserialize;

#[derive(Deserialize)]
struct Fields {
    frame_count: u32,
    duration: f64,
}
#[derive(Deserialize)]
struct Change {
    file: String,
    old: Fields,
    new: Fields,
}
#[derive(Deserialize)]
struct Corrections {
    animations: Vec<Change>,
}

pub fn apply_verified_animation_corrections(entries: &mut [RigEntry]) {
    let corrections: Corrections =
        serde_json::from_str(include_str!("../../data/asset-corrections.json")).unwrap();
    for change in corrections.animations {
        let file = format!("assets/{}", change.file);
        let mut matches = entries
            .iter_mut()
            .flat_map(|rig| rig.animations.iter_mut())
            .filter(|animation| animation.file == file);
        let animation = matches.next().expect("exact historical animation");
        assert_eq!(animation.frame_count, change.old.frame_count);
        assert_eq!(animation.duration, change.old.duration);
        animation.frame_count = change.new.frame_count;
        animation.duration = change.new.duration;
        assert!(matches.next().is_none());
    }
}

/// Public-source staging policy is immutable, explicit and independent of file existence.
/// The original historical oracle is preserved unchanged; only withheld variant rows are projected.
#[allow(dead_code)]
pub fn publication_scope() -> serde_json::Value {
    serde_json::from_str(include_str!("../../data/public-catalog-scope.json")).unwrap()
}
#[allow(dead_code)]
pub fn project_public_oracle(source: &mut serde_json::Value) {
    let scope = publication_scope();
    for (field, rows) in [("settings", "variations"), ("catalog", "model_variations")] {
        let rigs = if field == "settings" {
            &mut source[field]["rigs"]
        } else {
            &mut source[field]
        };
        for rig in rigs.as_array_mut().unwrap() {
            let key = rig["manifest_key"].as_str().unwrap().to_owned();
            if let Some(denied) = scope["withheld"][key].as_array() {
                let variants = rig[rows].as_array_mut().unwrap();
                let before = variants.len();
                variants.retain(|v| !denied.iter().any(|id| id == &v["name"]));
                assert_eq!(
                    before - variants.len(),
                    denied.len(),
                    "exact withheld inventory"
                );
            }
        }
    }
}
