//! Static shipped rig catalog candidate. No live scene, file IO, transport,
//! identity/fingerprint ownership or renderer selection belongs in this crate.
#![forbid(unsafe_code)]

pub mod hand_bone_removal;
pub mod historical_evidence;
pub mod license;
pub mod props;
pub mod rig_source_spec;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkeletonType {
    Fox,
    Human,
    Bird,
    Dragon,
    Kaiju,
    Spider,
    Snake,
    Fish,
    Horse,
    Error,
    None,
}

impl SkeletonType {
    /// The enum's declared TS order, distinct from the visible rig settings order.
    pub const ALL: [Self; 11] = [
        Self::Fox,
        Self::Human,
        Self::Bird,
        Self::Dragon,
        Self::Kaiju,
        Self::Spider,
        Self::Snake,
        Self::Fish,
        Self::Horse,
        Self::Error,
        Self::None,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Fox => "fox",
            Self::Human => "human",
            Self::Bird => "bird",
            Self::Dragon => "dragon",
            Self::Kaiju => "kaiju",
            Self::Spider => "spider",
            Self::Snake => "snake",
            Self::Fish => "fish",
            Self::Horse => "horse",
            Self::Error => "error",
            Self::None => "none",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.key() == key)
    }

    fn is_family(self) -> bool {
        !matches!(self, Self::Error | Self::None)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandSkeletonType {
    AllFingers,
    ThumbAndIndex,
    SimplifiedHand,
    SingleBone,
}

impl HandSkeletonType {
    pub const ALL: [Self; 4] = [
        Self::AllFingers,
        Self::ThumbAndIndex,
        Self::SimplifiedHand,
        Self::SingleBone,
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewCamera {
    pub position: [f64; 3],
    pub target: [f64; 3],
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VariationSettings {
    name: String,
    display_name: String,
    attribution: Option<String>,
    license: Option<String>,
    expand_arms: Option<f64>,
    pelvis_position_scale: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RigSettings {
    skeleton_type: SkeletonType,
    manifest_key: String,
    rig_display_name: String,
    animation_preview_folder: String,
    skeleton_template_image_url: String,
    position_tracking_bone_name: String,
    preview_camera: Option<PreviewCamera>,
    // Ordered literal projection from TS, never a sorted JSON object.
    #[serde(default)]
    variations: Vec<VariationSettings>,
    #[serde(default)]
    excluded_variations: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogSettings {
    rigs: Vec<RigSettings>,
    extra_reference_models: Vec<ReferenceModel>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    file: String,
    hash: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestVariation {
    name: String,
    file: String,
    hash: String,
    source: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestAnimation {
    name: String,
    file: String,
    hash: String,
    tags: Vec<String>,
    #[serde(rename = "loop")]
    loop_: bool,
    root_motion: bool,
    frame_count: u32,
    duration: f64,
    source: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestRig {
    fps: u32,
    model: ManifestFile,
    skeleton: ManifestFile,
    variations: Vec<ManifestVariation>,
    animations: Vec<ManifestAnimation>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetManifest {
    version: u32,
    generated: String,
    rigs: BTreeMap<String, ManifestRig>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelVariation {
    pub name: String,
    pub model_file: String,
    pub preview_image: String,
    pub display_name: String,
    pub attribution: String,
    pub license: String,
    #[serde(rename = "expandArms")]
    pub expand_arms: f64,
    pub pelvis_position_scale: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigAnimation {
    pub name: String,
    pub file: String,
    pub tags: Vec<String>,
    #[serde(rename = "loop")]
    pub loop_: bool,
    pub root_motion: bool,
    pub frame_count: u32,
    pub duration: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigEntry {
    pub skeleton_type: SkeletonType,
    pub manifest_key: String,
    pub rig_display_name: String,
    pub animation_preview_folder: String,
    pub skeleton_template_image_url: String,
    pub position_tracking_bone_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_camera: Option<PreviewCamera>,
    pub model_file: String,
    pub rig_file: String,
    pub fps: u32,
    pub animations: Vec<RigAnimation>,
    pub model_variations: Vec<ModelVariation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceModel {
    pub id: String,
    pub model_file: String,
    pub display_name: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewTheme {
    Dark,
    Light,
}

impl PreviewTheme {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];
    fn key(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewUrls {
    pub video: String,
    pub poster: String,
    pub animated_image: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    pub entries: Vec<RigEntry>,
    pub reference_models: Vec<ReferenceModel>,
    pub manifest_version: u32,
    pub manifest_generated: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogError {
    InvalidSettings,
    InvalidManifest,
    MissingRig(String),
    UnexpectedRig(String),
    DuplicateRig,
    InvalidEntry(String),
    DuplicateVariation(String),
    MissingConfiguredVariation(String),
    DuplicateAnimation(String),
    InvalidReferenceModel,
}

/// Shipped keys are ASCII names, not arbitrary paths. Reject rather than
/// accepting an unknown or unsafe future source until independently reviewed.
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn preview_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'-'))
}

fn relative_path(value: &str) -> bool {
    !value.is_empty()
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b' '))
        })
}

fn asset_file(key: &str, file: &str, hash: &str) -> bool {
    relative_path(file)
        && file.starts_with(&format!("{key}/"))
        && file.ends_with(".glb")
        && hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn asset_path(file: &str) -> String {
    format!("assets/{file}")
}

fn display_name(name: &str) -> String {
    // All admitted variation identifiers are ASCII. This exactly matches TS
    // split(/[-_]/), charAt(0).toUpperCase()+slice(1), then join(" ").
    name.split(['-', '_'])
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| format!("{}{}", first.to_ascii_uppercase(), chars.as_str()))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn create_variation(
    key: &str,
    variation: &ManifestVariation,
    settings: Option<&VariationSettings>,
) -> ModelVariation {
    ModelVariation {
        name: variation.name.clone(),
        model_file: asset_path(&variation.file),
        preview_image: format!("variation-previews/{key}/{}.png", variation.name),
        display_name: settings
            .map(|v| v.display_name.clone())
            .unwrap_or_else(|| display_name(&variation.name)),
        attribution: settings
            .and_then(|v| v.attribution.clone())
            .unwrap_or_default(),
        license: settings
            .and_then(|v| v.license.clone())
            .unwrap_or_else(|| "CC0".into()),
        expand_arms: settings.and_then(|v| v.expand_arms).unwrap_or(0.0),
        pelvis_position_scale: settings
            .and_then(|v| v.pelvis_position_scale)
            .unwrap_or(1.0),
    }
}

impl Catalog {
    pub fn by_key(&self, key: &str) -> Option<&RigEntry> {
        self.by_skeleton_type(SkeletonType::from_key(key)?)
    }

    pub fn by_skeleton_type(&self, skeleton_type: SkeletonType) -> Option<&RigEntry> {
        self.entries
            .iter()
            .find(|entry| entry.skeleton_type == skeleton_type)
    }

    /// The native renderer's installed asset IDs are not logical family keys.
    /// Fish is exactly "fish" in the UI/MCP, "shark" in the asset manifest.
    pub fn by_asset_key(&self, asset_key: &str) -> Option<&RigEntry> {
        self.entries
            .iter()
            .find(|entry| entry.manifest_key == asset_key)
    }

    pub fn rig_file_for(&self, skeleton_type: SkeletonType) -> Option<&str> {
        self.by_skeleton_type(skeleton_type)
            .map(|rig| rig.rig_file.as_str())
    }

    pub fn animations_for(&self, skeleton_type: SkeletonType) -> &[RigAnimation] {
        self.by_skeleton_type(skeleton_type)
            .map(|rig| rig.animations.as_slice())
            .unwrap_or_default()
    }

    /// Exact existing paths for known shipped entries, not arbitrary custom
    /// imports or historical extra media. No fallback to a base/first rig.
    pub fn preview_urls(
        &self,
        skeleton_type: SkeletonType,
        theme: PreviewTheme,
        name: &str,
    ) -> Option<PreviewUrls> {
        let rig = self.by_skeleton_type(skeleton_type)?;
        if !rig.animations.iter().any(|entry| entry.name == name) {
            return None;
        }
        let base = format!(
            "../animpreviews/{}/{}_{name}",
            rig.animation_preview_folder,
            theme.key()
        );
        Some(PreviewUrls {
            video: format!("{base}.mp4"),
            poster: format!("{base}.webp"),
            animated_image: format!("{base}.anim.webp"),
        })
    }
}

/// Pure candidate from the extracted TS settings and the pinned existing
/// manifest. Missing/duplicate/unreviewed identities fail closed rather than
/// producing a partial catalog; current nine-rig source has no such warnings.
pub fn build_catalog(settings_json: &str, manifest_json: &str) -> Result<Catalog, CatalogError> {
    let settings: CatalogSettings =
        serde_json::from_str(settings_json).map_err(|_| CatalogError::InvalidSettings)?;
    let manifest: AssetManifest =
        serde_json::from_str(manifest_json).map_err(|_| CatalogError::InvalidManifest)?;
    build_catalog_parts(settings, manifest)
}

fn build_catalog_parts(
    settings: CatalogSettings,
    manifest: AssetManifest,
) -> Result<Catalog, CatalogError> {
    let mut families = BTreeSet::new();
    let mut asset_keys = BTreeSet::new();
    let mut entries = Vec::new();
    for setting in &settings.rigs {
        let key = &setting.manifest_key;
        let invalid = || CatalogError::InvalidEntry(key.clone());
        if !setting.skeleton_type.is_family()
            || !identifier(key)
            || !identifier(&setting.animation_preview_folder)
            || !identifier(&setting.position_tracking_bone_name)
            || !relative_path(&setting.skeleton_template_image_url)
            || setting.rig_display_name.is_empty()
            || setting.preview_camera.as_ref().is_some_and(|cam| {
                cam.position
                    .iter()
                    .chain(cam.target.iter())
                    .any(|x| !x.is_finite())
            })
        {
            return Err(invalid());
        }
        if !families.insert(setting.skeleton_type) || !asset_keys.insert(key.as_str()) {
            return Err(CatalogError::DuplicateRig);
        }
        let rig = manifest
            .rigs
            .get(key)
            .ok_or_else(|| CatalogError::MissingRig(key.clone()))?;
        if rig.fps == 0
            || !asset_file(key, &rig.model.file, &rig.model.hash)
            || !asset_file(key, &rig.skeleton.file, &rig.skeleton.hash)
        {
            return Err(invalid());
        }
        let mut variant_names = BTreeSet::new();
        for variant in &rig.variations {
            if !identifier(&variant.name)
                || !asset_file(key, &variant.file, &variant.hash)
                || variant.source.is_empty()
            {
                return Err(invalid());
            }
            if !variant_names.insert(variant.name.as_str()) {
                return Err(CatalogError::DuplicateVariation(variant.name.clone()));
            }
        }
        let mut configured_names = BTreeSet::new();
        for variant in &setting.variations {
            if !configured_names.insert(variant.name.as_str()) {
                return Err(CatalogError::DuplicateVariation(variant.name.clone()));
            }
            if !variant_names.contains(variant.name.as_str()) {
                return Err(CatalogError::MissingConfiguredVariation(
                    variant.name.clone(),
                ));
            }
            if variant.display_name.is_empty()
                || variant.expand_arms.is_some_and(|v| !v.is_finite())
                || variant
                    .pelvis_position_scale
                    .is_some_and(|v| !v.is_finite() || v <= 0.0)
            {
                return Err(invalid());
            }
        }
        let mut included: Vec<_> = rig
            .variations
            .iter()
            .filter(|variant| !setting.excluded_variations.contains(&variant.name))
            .collect();
        // Stable sort preserves manifest order among unconfigured entries.
        included.sort_by_key(|variant| {
            setting
                .variations
                .iter()
                .position(|v| v.name == variant.name)
                .unwrap_or(usize::MAX)
        });
        let model_variations = included
            .into_iter()
            .map(|variant| {
                create_variation(
                    key,
                    variant,
                    setting.variations.iter().find(|v| v.name == variant.name),
                )
            })
            .collect();

        let mut names = BTreeSet::new();
        let mut files = BTreeSet::new();
        let mut animations = Vec::new();
        for animation in &rig.animations {
            if !preview_name(&animation.name)
                || !asset_file(key, &animation.file, &animation.hash)
                || animation.source.is_empty()
                || animation.frame_count == 0
                || !animation.duration.is_finite()
                || animation.duration < 0.0
            {
                return Err(invalid());
            }
            if !names.insert(animation.name.as_str()) || !files.insert(animation.file.as_str()) {
                return Err(CatalogError::DuplicateAnimation(animation.name.clone()));
            }
            animations.push(RigAnimation {
                name: animation.name.clone(),
                file: asset_path(&animation.file),
                tags: animation.tags.clone(),
                loop_: animation.loop_,
                root_motion: animation.root_motion,
                frame_count: animation.frame_count,
                duration: animation.duration,
            });
        }
        entries.push(RigEntry {
            skeleton_type: setting.skeleton_type,
            manifest_key: key.clone(),
            rig_display_name: setting.rig_display_name.clone(),
            animation_preview_folder: setting.animation_preview_folder.clone(),
            skeleton_template_image_url: setting.skeleton_template_image_url.clone(),
            position_tracking_bone_name: setting.position_tracking_bone_name.clone(),
            preview_camera: setting.preview_camera.clone(),
            model_file: asset_path(&rig.model.file),
            rig_file: asset_path(&rig.skeleton.file),
            fps: rig.fps,
            animations,
            model_variations,
        });
    }
    for key in manifest.rigs.keys() {
        if !asset_keys.contains(key.as_str()) {
            return Err(CatalogError::UnexpectedRig(key.clone()));
        }
    }
    let mut reference_models: Vec<_> = entries
        .iter()
        .map(|rig| ReferenceModel {
            id: rig.skeleton_type.key().into(),
            model_file: rig.model_file.clone(),
            display_name: rig.rig_display_name.clone(),
        })
        .collect();
    for extra in settings.extra_reference_models {
        if !identifier(&extra.id)
            || !relative_path(&extra.model_file)
            || extra.display_name.is_empty()
            || reference_models
                .iter()
                .any(|model| model.id == extra.id || model.model_file == extra.model_file)
        {
            return Err(CatalogError::InvalidReferenceModel);
        }
        reference_models.push(extra);
    }
    Ok(Catalog {
        entries,
        reference_models,
        manifest_version: manifest.version,
        manifest_generated: manifest.generated,
    })
}

/// Candidate's one generated settings source and existing checked-in asset
/// manifest; no runtime checkout/file lookup and no separate hand-authored list.
pub fn bundled_catalog() -> Result<Catalog, CatalogError> {
    build_catalog(
        include_str!("../data/settings.json"),
        include_str!("../../../native-assets/assets/manifest.json"),
    )
}

/// Licensed native curated overlay. Keep the frozen historical base projection
/// immutable; exact added GLB/PNG provenance is declared in the separate overlay.
#[derive(Deserialize)]
struct CuratedHumanoidCatalog {
    schema: String,
    restored: Vec<CuratedHumanoidRow>,
}

#[derive(Deserialize)]
struct CuratedHumanoidRow {
    manifest: ManifestVariation,
    settings: VariationSettings,
}

/// Desktop-only curated model library. The source gold mannequin remains a
/// regression/reference asset but the split-face derivative is the only
/// selectable male mannequin. Two selected original models retain their
/// exact bind poses, adjustment settings and texture data.
pub fn bundled_native_catalog() -> Result<Catalog, CatalogError> {
    let local: CuratedHumanoidCatalog =
        serde_json::from_str(include_str!("../data/curated-humanoid-catalog.json"))
            .map_err(|_| CatalogError::InvalidSettings)?;
    if local.schema != "m2m-curated-humanoid-catalog/v1" {
        return Err(CatalogError::InvalidSettings);
    }

    let mut settings: CatalogSettings = serde_json::from_str(include_str!("../data/settings.json"))
        .map_err(|_| CatalogError::InvalidSettings)?;
    let mut manifest: AssetManifest =
        serde_json::from_str(include_str!("../../../native-assets/assets/manifest.json"))
            .map_err(|_| CatalogError::InvalidManifest)?;
    let human_settings = settings
        .rigs
        .iter_mut()
        .find(|rig| rig.skeleton_type == SkeletonType::Human)
        .ok_or_else(|| CatalogError::MissingRig("human".into()))?;
    let human_manifest = manifest
        .rigs
        .get_mut("human")
        .ok_or_else(|| CatalogError::MissingRig("human".into()))?;
    for row in local.restored {
        if row.manifest.name != row.settings.name {
            return Err(CatalogError::InvalidSettings);
        }
        human_settings.variations.push(row.settings);
        human_manifest.variations.push(row.manifest);
    }
    let mut catalog = build_catalog_parts(settings, manifest)?;
    let human = catalog
        .entries
        .iter_mut()
        .find(|rig| rig.skeleton_type == SkeletonType::Human)
        .ok_or_else(|| CatalogError::MissingRig("human".into()))?;
    let base = human
        .model_variations
        .iter_mut()
        .find(|v| v.name == "base")
        .ok_or_else(|| CatalogError::MissingConfiguredVariation("human/base".into()))?;
    base.name = "mannequin-split-face".into();
    base.model_file = "assets/human/variations/mannequin-split-face.glb".into();
    base.display_name = "Male Mannequin".into();
    base.attribution = format!("{} · Rust Fork", base.attribution);

    // Explicit user-approved order and exact membership. Refuse an accidental
    // extra humanoid instead of silently publishing it in the Explore grid.
    let curated = [
        "mannequin-split-face",
        "mannequin-female",
        "zombie",
        "sintel",
        "bunny",
    ];
    if human.model_variations.len() != curated.len()
        || !curated
            .iter()
            .all(|id| human.model_variations.iter().any(|v| v.name == *id))
    {
        return Err(CatalogError::InvalidEntry("human curated inventory".into()));
    }
    human.model_variations.sort_by_key(|v| {
        curated
            .iter()
            .position(|id| *id == v.name)
            .unwrap_or(usize::MAX)
    });
    Ok(catalog)
}

mod static_adapter;
pub use static_adapter::{
    shipped_static_catalog, NativeModelError, NativeModelSpec, StaticCatalogSnapshot,
    StaticRigSummary,
};
