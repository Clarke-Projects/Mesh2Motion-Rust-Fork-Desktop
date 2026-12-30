//! Pure static props-catalog projection (M2M-035, ledger row 136 — PropCatalog.ts).
//!
//! Mirrors the TS `PropCatalog` STATIC projection exactly: category display names,
//! per-prop settings (display name, optional category override, optional model
//! offset), JS-style display-name derivation, configured-first stable ordering,
//! `assets/`-prefixed paths, constant default hand-mount offsets, and the
//! configured-not-in-manifest warnings (returned as data instead of console.warn).
//! Fail-closed manifests (`deny_unknown_fields`) — a deliberate difference from the
//! TS path's lenient `JSON.parse` (documented per the lane assignment).
//!
//! OUT OF SCOPE: GLTFLoader/model cache/clone/traverse object observation,
//! mounting into scenes, shared ABI/wiring. The TS `SkeletonType` enum lane is on
//! hold; this crate already owns an equivalent public `SkeletonType`, used here.
//!
//! Platform notes (documented differences):
//! - `display_name_from_manifest_name` operates on Unicode scalars; JS operates on
//!   UTF-16 code units. Identical for the ASCII names this catalog ships; a non-BMP
//!   first character would differ (unreachable in the shipped manifest).
//! - Rotation is the identity Euler `(0, 0, 0)` (TS `new Euler()`).
//! - Warnings mirror the TS `console.warn` texts verbatim.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::SkeletonType;

/// Props-manifest file entry `{file, hash}` — shape-identical to the crate's private
/// rig `ManifestFile`; duplicated here to keep the public props API self-contained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub file: String,
    pub hash: String,
}

/// Bounding-box dimensions of a prop (TS `ManifestProp.dimensions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropDimensions {
    pub width: f64,
    pub depth: f64,
    pub height: f64,
}

/// One props-manifest entry (TS `ManifestProp` interface, field-for-field).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestProp {
    pub name: String,
    pub display_name: String,
    pub file: String,
    pub hash: String,
    pub preview: ManifestFile,
    pub category: String,
    pub tags: Vec<String>,
    pub dimensions: PropDimensions,
    pub vertices: u64,
    pub triangles: u64,
    pub materials: Vec<String>,
}

/// The props manifest document (TS `PropsManifest` interface, field-for-field).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropsManifest {
    pub version: u32,
    pub generated: String,
    pub categories: Vec<String>,
    pub props: Vec<ManifestProp>,
}

/// Which hand a prop mounts to (TS `PropSide`).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropSide {
    Left,
    Right,
}

/// TS `PropSelection` (`{left: PropId, right: PropId}`); `PropId` is a plain
/// manifest-name string (TS `type PropId = string`), so the fields are `String`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropSelection {
    pub left: String,
    pub right: String,
}

/// Pure mount offset triple. `rotation` is the identity Euler (TS `new Euler()`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MountOffset {
    pub along_hand: f64,
    pub below_palm: f64,
    pub rotation: [f64; 3],
}

impl MountOffset {
    /// The catalog's constant default hand offset (TS `default_mount_offsets`).
    pub const fn default_hand_offset() -> Self {
        Self {
            along_hand: 0.09,
            below_palm: 0.035,
            rotation: [0.0, 0.0, 0.0],
        }
    }
}

/// One projected catalog definition (TS `PropDefinition`, pure fields only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PropDefinition {
    pub id: String,
    pub display_name: String,
    pub category: String,
    pub asset_path: String,
    pub preview_path: String,
    pub model_offset_y: f64,
    pub default_mount_offsets: BTreeMap<PropSide, MountOffset>,
    /// Always empty from `project_catalog` (TS initialises `{}`); kept for contract
    /// shape and for `mount_offset` rig-first lookups.
    pub rig_mount_offsets: BTreeMap<SkeletonType, BTreeMap<PropSide, MountOffset>>,
}

/// Per-prop settings table entry (TS `PropSettings`, keyed by manifest name).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PropSetting {
    pub name: &'static str,
    pub display_name: &'static str,
    /// Overrides the `category_names` group (TS `PropSettings.category`).
    pub category: Option<&'static str>,
    /// Overrides the default 0.0 (TS `PropSettings.model_offset_y`; unused by the
    /// shipped catalog — kept for contract fidelity).
    pub model_offset_y: Option<f64>,
}

/// Picker display group per props-manifest category (TS `category_names`, source order).
const CATEGORY_NAMES: &[(&str, &str)] = &[
    ("spear", "Polearms"),
    ("halberd", "Polearms"),
    ("staff", "Staves"),
    ("arrow", "Ranged"),
    ("bow", "Ranged"),
    ("axe", "Axes"),
    ("dagger", "Daggers"),
    ("fistweapon", "Fist Weapons"),
    ("hammer", "Hammers"),
    ("shield", "Shields"),
    ("sword", "Swords"),
    ("wand", "Wands"),
    ("guns", "Guns"),
];

/// Per-prop settings (TS `prop_settings`), in SOURCE ORDER — this order defines the
/// configured display order of the catalog.
const PROP_SETTINGS: &[PropSetting] = &[
    PropSetting {
        name: "spear_A",
        display_name: "Spear",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "halberd",
        display_name: "Halberd",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "staff_A",
        display_name: "Wooden Quarterstaff",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "staff_B",
        display_name: "Crystal-Topped Staff",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "arrow_A",
        display_name: "Arrow",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "arrow_B",
        display_name: "Home made Arrow",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "bow_A",
        display_name: "Wooden Recurve Bow",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "bow_A_withString",
        display_name: "Wooden Recurve Bow with Bowstring",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "bow_B",
        display_name: "Ornate Recurve Bow",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "bow_B_withString",
        display_name: "Ornate Recurve Bow with Bowstring",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "axe_A",
        display_name: "Battle Axe",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "axe_B",
        display_name: "Large Battle Axe",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "axe_C",
        display_name: "Broad-Headed Battle Axe",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "dagger_A",
        display_name: "Double-Edged Dagger",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "dagger_B",
        display_name: "Sai",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Knife_1",
        display_name: "Combat Knife",
        category: Some("Daggers"),
        model_offset_y: None,
    },
    PropSetting {
        name: "Knife_2",
        display_name: "Hunting Knife",
        category: Some("Daggers"),
        model_offset_y: None,
    },
    PropSetting {
        name: "fistweapon_A",
        display_name: "Brass Knuckles",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "fistweapon_B",
        display_name: "Tekko-Kagi (Hand Claws)",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "hammer_A",
        display_name: "Sledgehammer",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "hammer_B",
        display_name: "Spiked War Hammer",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "hammer_C",
        display_name: "Wooden Spiked Bat",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "shield_A",
        display_name: "Round Shield",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "shield_B",
        display_name: "Heater Shield",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "shield_C",
        display_name: "Kite Shield",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "sword_A",
        display_name: "Cartoon Sword",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "sword_B",
        display_name: "Short Sword",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "sword_C",
        display_name: "Katana",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "sword_D",
        display_name: "Rapier",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "sword_E",
        display_name: "Greatsword",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "wand_A",
        display_name: "Crystal Wand",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Pistol",
        display_name: "Pistol",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Revolver",
        display_name: "Revolver",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Revolver_Small",
        display_name: "Snub-Nose Revolver",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "SMG",
        display_name: "Submachine Gun",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "AK",
        display_name: "Assault Rifle",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Shotgun",
        display_name: "Shotgun",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Sniper",
        display_name: "Sniper Rifle",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Sniper_2",
        display_name: "Heavy Sniper Rifle",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "GrenadeLauncher",
        display_name: "Grenade Launcher",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "RocketLauncher",
        display_name: "Rocket Launcher",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "ShortCannon",
        display_name: "Hand Cannon",
        category: None,
        model_offset_y: None,
    },
    PropSetting {
        name: "Shovel",
        display_name: "Shovel",
        category: Some("Tools"),
        model_offset_y: None,
    },
    PropSetting {
        name: "Sickle",
        display_name: "Sickle",
        category: Some("Tools"),
        model_offset_y: None,
    },
];

/// TS `display_name_from_manifest_name`: split on `-`/`_`, upper-case the first
/// character of each word, join with spaces. Empty segments yield empty words
/// (JS `split` keeps them — `"a__b"` -> `"A  B"`, `"-a"` -> `" A"`).
pub fn display_name_from_manifest_name(name: &str) -> String {
    name.split(['-', '_'])
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut upper = first.to_uppercase().collect::<String>();
                    upper.push_str(chars.as_str());
                    upper
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// TS `create_definitions` warning text for a configured name missing from the manifest.
fn missing_setting_warning(name: &str) -> String {
    format!("PropCatalog: prop '{name}' is not in the props manifest")
}

/// TS `create_definition` for one manifest prop.
fn create_definition(prop: &ManifestProp) -> PropDefinition {
    let settings = PROP_SETTINGS
        .iter()
        .find(|setting| setting.name == prop.name);
    // TS: settings?.category ?? category_names[category] ?? display_name_from_manifest_name(category)
    let category = match settings.and_then(|setting| setting.category) {
        Some(override_category) => override_category.to_string(),
        None => CATEGORY_NAMES
            .iter()
            .find(|(key, _)| *key == prop.category)
            .map_or_else(
                || display_name_from_manifest_name(&prop.category),
                |(_, value)| value.to_string(),
            ),
    };
    PropDefinition {
        id: prop.name.clone(),
        display_name: settings.map_or_else(
            || display_name_from_manifest_name(&prop.name),
            |setting| setting.display_name.to_string(),
        ),
        category,
        asset_path: format!("assets/{}", prop.file),
        preview_path: format!("assets/{}", prop.preview.file),
        model_offset_y: settings
            .and_then(|setting| setting.model_offset_y)
            .unwrap_or(0.0),
        default_mount_offsets: BTreeMap::from([
            (PropSide::Left, MountOffset::default_hand_offset()),
            (PropSide::Right, MountOffset::default_hand_offset()),
        ]),
        rig_mount_offsets: BTreeMap::new(),
    }
}

/// Pure projection result: the ordered definitions plus the TS warnings as data.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectionResult {
    pub definitions: Vec<PropDefinition>,
    pub warnings: Vec<String>,
}

/// TS `create_definitions`: warn for configured names missing from the manifest
/// (configured order), then sort configured-first in configured order with the rest
/// in manifest order (stable — the TS comparator's `Infinity - Infinity = NaN`
/// behaves as 0 in V8, preserving manifest order among unconfigured props; the
/// `usize::MAX` tie under `sort_by_key` is stable and equivalent), then project.
pub fn project_catalog(manifest: &PropsManifest) -> ProjectionResult {
    let warnings: Vec<String> = PROP_SETTINGS
        .iter()
        .filter(|setting| !manifest.props.iter().any(|prop| prop.name == setting.name))
        .map(|setting| missing_setting_warning(setting.name))
        .collect();

    let mut sorted: Vec<&ManifestProp> = manifest.props.iter().collect();
    sorted.sort_by_key(|prop| {
        PROP_SETTINGS
            .iter()
            .position(|setting| setting.name == prop.name)
            .unwrap_or(usize::MAX)
    });

    let definitions = sorted.iter().map(|prop| create_definition(prop)).collect();
    ProjectionResult {
        definitions,
        warnings,
    }
}

/// The shipped props catalog is derived from the exact same source asset
/// manifest used by the package, once per Rust process. The host never
/// imports or serializes a parallel copy of this immutable input.
pub fn shipped_props_catalog() -> Result<&'static ProjectionResult, &'static serde_json::Error> {
    static SHIPPED: std::sync::OnceLock<Result<ProjectionResult, serde_json::Error>> =
        std::sync::OnceLock::new();
    SHIPPED
        .get_or_init(|| {
            serde_json::from_str::<PropsManifest>(include_str!(
                "../../../native-assets/assets/props_manifest.json"
            ))
            .map(|manifest| project_catalog(&manifest))
        })
        .as_ref()
}

/// TS `supported_skeleton_types` (pure static list; this crate owns `SkeletonType`).
pub fn supported_skeleton_types() -> [SkeletonType; 2] {
    [SkeletonType::Human, SkeletonType::Kaiju]
}

/// TS `is_supported_skeleton`.
pub fn is_supported_skeleton(skeleton_type: SkeletonType) -> bool {
    supported_skeleton_types().contains(&skeleton_type)
}

/// TS `mount_offset`: rig-specific offset first, else the default hand offset.
/// `None` only when both maps lack the side — unreachable for projected definitions
/// (both sides always present); the TS `??` chain would yield `undefined` there.
pub fn mount_offset(
    definition: &PropDefinition,
    skeleton_type: SkeletonType,
    side: PropSide,
) -> Option<MountOffset> {
    definition
        .rig_mount_offsets
        .get(&skeleton_type)
        .and_then(|offsets| offsets.get(&side))
        .or_else(|| definition.default_mount_offsets.get(&side))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_prop(name: &str, category: &str, file: &str) -> ManifestProp {
        ManifestProp {
            name: name.to_string(),
            display_name: name.to_string(),
            file: file.to_string(),
            hash: "0123456789abcdef".to_string(),
            preview: ManifestFile {
                file: format!("props/preview/{name}.png"),
                hash: "abcdef0123456789".to_string(),
            },
            category: category.to_string(),
            tags: vec![category.to_string()],
            dimensions: PropDimensions {
                width: 0.0668,
                depth: 0.0771,
                height: 0.6072,
            },
            vertices: 97,
            triangles: 64,
            materials: vec!["weapons".to_string()],
        }
    }

    fn manifest(props: Vec<ManifestProp>) -> PropsManifest {
        PropsManifest {
            version: 1,
            generated: "2026-12-27T00:00:00Z".to_string(),
            categories: CATEGORY_NAMES
                .iter()
                .map(|(key, _)| key.to_string())
                .collect(),
            props,
        }
    }

    /// TS comment example: 'fistweapon_A_stacked' -> 'Fistweapon A Stacked'.
    #[test]
    fn display_name_derivation_matches_js_semantics() {
        assert_eq!(
            display_name_from_manifest_name("fistweapon_A_stacked"),
            "Fistweapon A Stacked"
        );
        assert_eq!(display_name_from_manifest_name("Spear_A"), "Spear A");
        assert_eq!(display_name_from_manifest_name("a-b_c"), "A B C");
        // JS split keeps empty segments: "a__b" -> ["a","","b"] -> "A  B"; "-a" -> ["", "a"] -> " A".
        assert_eq!(display_name_from_manifest_name("a__b"), "A  B");
        assert_eq!(display_name_from_manifest_name("-a"), " A");
        assert_eq!(display_name_from_manifest_name(""), "");
        assert_eq!(display_name_from_manifest_name("_"), " ");
    }

    #[test]
    fn category_resolution_cascade() {
        // settings override wins (Knife_1 -> 'Daggers', not the category_names group)
        let props = vec![manifest_prop("Knife_1", "dagger", "props/Knife_1.glb")];
        let result = project_catalog(&manifest(props));
        assert_eq!(result.definitions[0].category, "Daggers");
        // category_names table (sword -> 'Swords')
        let props = vec![manifest_prop("sword_A", "sword", "props/sword_A.glb")];
        let result = project_catalog(&manifest(props));
        assert_eq!(result.definitions[0].category, "Swords");
        // unknown category falls back to JS-style derivation
        let props = vec![manifest_prop("tool_X", "hand_tool", "props/tool_X.glb")];
        let result = project_catalog(&manifest(props));
        assert_eq!(result.definitions[0].category, "Hand Tool");
    }

    #[test]
    fn configured_first_then_manifest_order_stable() {
        // Manifest order deliberately reversed vs configured order.
        let props = vec![
            manifest_prop("halberd", "halberd", "props/halberd.glb"),
            manifest_prop("unconfigured_z", "sword", "props/unconfigured_z.glb"),
            manifest_prop("spear_A", "spear", "props/spear_A.glb"),
            manifest_prop("unconfigured_a", "axe", "props/unconfigured_a.glb"),
        ];
        let result = project_catalog(&manifest(props));
        let ids: Vec<&str> = result.definitions.iter().map(|d| d.id.as_str()).collect();
        // Configured first IN CONFIGURED ORDER (spear_A before halberd per PROP_SETTINGS),
        // then unconfigured in MANIFEST order (stable).
        assert_eq!(
            ids,
            vec!["spear_A", "halberd", "unconfigured_z", "unconfigured_a"]
        );
    }

    #[test]
    fn warnings_mirror_ts_console_warn_texts() {
        // Manifest lacks several configured names -> one warning each, configured order.
        let props = vec![manifest_prop("spear_A", "spear", "props/spear_A.glb")];
        let result = project_catalog(&manifest(props));
        assert!(!result.warnings.is_empty());
        assert_eq!(
            result.warnings[0],
            "PropCatalog: prop 'halberd' is not in the props manifest"
        );
        // All configured present -> no warnings.
        let all: Vec<ManifestProp> = PROP_SETTINGS
            .iter()
            .map(|s| manifest_prop(s.name, "sword", "props/x.glb"))
            .collect();
        let result = project_catalog(&manifest(all));
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn definition_fields_and_paths() {
        let props = vec![manifest_prop("arrow_A", "arrow", "props/arrow_A.glb")];
        let result = project_catalog(&manifest(props));
        let def = &result.definitions[0];
        assert_eq!(def.id, "arrow_A");
        assert_eq!(def.display_name, "Arrow"); // settings override, not derived
        assert_eq!(def.category, "Ranged");
        assert_eq!(def.asset_path, "assets/props/arrow_A.glb");
        assert_eq!(def.preview_path, "assets/props/preview/arrow_A.png");
        assert_eq!(def.model_offset_y, 0.0);
        assert_eq!(def.default_mount_offsets.len(), 2);
        assert_eq!(
            def.default_mount_offsets[&PropSide::Left],
            MountOffset::default_hand_offset()
        );
        assert_eq!(def.default_mount_offsets[&PropSide::Right].along_hand, 0.09);
        assert!(def.rig_mount_offsets.is_empty());
    }

    #[test]
    fn mount_offset_and_skeleton_support() {
        let props = vec![manifest_prop("arrow_A", "arrow", "props/arrow_A.glb")];
        let def = &project_catalog(&manifest(props)).definitions[0];
        // No rig offsets -> default hand offsets for both sides.
        for side in [PropSide::Left, PropSide::Right] {
            let offset = mount_offset(def, SkeletonType::Human, side).expect("default present");
            assert_eq!(offset.along_hand, 0.09);
            assert_eq!(offset.below_palm, 0.035);
            assert_eq!(offset.rotation, [0.0, 0.0, 0.0]);
        }
        assert!(is_supported_skeleton(SkeletonType::Human));
        assert!(is_supported_skeleton(SkeletonType::Kaiju));
        assert!(!is_supported_skeleton(SkeletonType::Fox));
        assert!(!is_supported_skeleton(SkeletonType::Bird));
    }

    /// TS `PropSelection` shape: {left, right} manifest-name strings (PropId = string).
    #[test]
    fn prop_selection_roundtrips() {
        let selection = PropSelection {
            left: "sword_C".to_string(),
            right: "dagger_A".to_string(),
        };
        let json = serde_json::to_string(&selection).expect("serialize");
        assert_eq!(json, r#"{"left":"sword_C","right":"dagger_A"}"#);
        let back: PropSelection = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, selection);
    }

    /// Fail-closed contract: unknown manifest fields are a parse error (deliberate
    /// difference from the TS path's lenient JSON.parse).
    #[test]
    fn unknown_manifest_fields_are_refused() {
        let good = r#"{"version":1,"generated":"g","categories":[],"props":[]}"#;
        assert!(serde_json::from_str::<PropsManifest>(good).is_ok());
        let unknown_top = r#"{"version":1,"generated":"g","categories":[],"props":[],"extra":1}"#;
        assert!(serde_json::from_str::<PropsManifest>(unknown_top).is_err());
        let unknown_prop = r#"{"version":1,"generated":"g","categories":[],"props":[{"name":"a","display_name":"a","file":"f","hash":"h","preview":{"file":"p","hash":"h"},"category":"c","tags":[],"dimensions":{"width":0.0,"depth":0.0,"height":0.0},"vertices":1,"triangles":1,"materials":[],"bonus":true}]}"#;
        assert!(serde_json::from_str::<PropsManifest>(unknown_prop).is_err());
    }
}
