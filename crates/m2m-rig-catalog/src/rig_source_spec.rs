//! Pure rig-source resolution core — M2M-035 ledger rows 285/286
//! (`lib/referenceRig/rigSourceSpec.ts` + the pure half of `privateRigSourceQA.ts`).
//!
//! Frozen oracle: `tests/fixtures/rig_source_spec_frozen.json` — captured from the ACTUAL
//! TS functions running against the REAL shipped catalog (the TS `RigConfig.all` already
//! reads `rustRigCatalogEntries()`, i.e. the same Rust catalog this module reuses via
//! [`Catalog::by_key`]), plus synthetic `preflight_historical_rig` inputs covering every
//! branch. Captured 2026-12-27, sha256 `16b888348ed6dc0d…`.
//!
//! The TS layer is a thin adapter over the Rust catalog; this module completes the loop by
//! moving the resolution logic itself into Rust. `private_rig_source_qa_armed` (env +
//! Tauri IPC) stays adapter-side and is NOT ported.
//!
//! Frozen semantics (oracle-backed):
//! - Source ids: `reference` (recipe `template-rebind-v1`), `legacy-authoring-v1` (recipe
//!   `legacy-authoring-embedded-skin-v1`), `variant/<name>` (recipe
//!   `embedded-skin-reparent-v1`).
//! - `list_rig_sources` order: reference, then every manifest variation in manifest order,
//!   then legacy-authoring. `resolve_rig_source` never falls back to "base"/first.
//! - Legacy source uses the historical evidence's `legacy_model.path` (the exact former
//!   concrete model), not the current visual variant.
//! - `resolve_historical_rig` matches the reference/legacy fingerprint, then requires the
//!   resolved source's model/template paths to equal the evidence paths, else
//!   `source-unavailable`. Unknown family or unmatched fingerprint → `unknown-identity`.
//! - `private_source_choices` derives `qa-reference-v1` / `qa-legacy-authoring-v1` /
//!   `qa-variant-<name>`, validates `^[A-Za-z0-9_-]+$`, refuses duplicates and invalid
//!   identities with `RIG_UNAVAILABLE: invalid private source identity`.
//! - `preflight_historical_rig` is identity-only (no document payload validation): branch
//!   order source → asset → live-identity → bone-topology (count, then per-bone
//!   id/index/parent_id/display_name), else `verified`.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use crate::historical_evidence::{historical_evidence, AssetRef};
use crate::Catalog;

pub const REFERENCE_SOURCE_ID: &str = "reference";
pub const LEGACY_AUTHORING_SOURCE_ID: &str = "legacy-authoring-v1";
const RECIPE_TEMPLATE_REBIND: &str = "template-rebind-v1";
const RECIPE_EMBEDDED_SKIN_REPARENT: &str = "embedded-skin-reparent-v1";
const RECIPE_LEGACY_AUTHORING: &str = "legacy-authoring-embedded-skin-v1";
const VARIANT_PREFIX: &str = "variant/";

/// One concrete rig source. Untagged so it serializes to the exact flat object shape the
/// TS oracle emits (field set differs per source kind).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RigSourceSpec {
    Reference(ReferenceSourceSpec),
    Variant(VariantSourceSpec),
    LegacyAuthoring(LegacyAuthoringSourceSpec),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReferenceSourceSpec {
    pub family: String,
    pub source_id: String,
    pub recipe: String,
    pub model_file: String,
    pub template_file: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VariantSourceSpec {
    pub family: String,
    pub source_id: String,
    pub recipe: String,
    pub variation_id: String,
    pub model_file: String,
    pub label: String,
    pub expand_arms: f64,
    pub pelvis_position_scale: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LegacyAuthoringSourceSpec {
    pub family: String,
    pub source_id: String,
    pub recipe: String,
    pub model_file: String,
    pub label: String,
}

impl RigSourceSpec {
    pub fn family(&self) -> &str {
        match self {
            Self::Reference(s) => &s.family,
            Self::Variant(s) => &s.family,
            Self::LegacyAuthoring(s) => &s.family,
        }
    }
    pub fn source_id(&self) -> &str {
        match self {
            Self::Reference(s) => &s.source_id,
            Self::Variant(s) => &s.source_id,
            Self::LegacyAuthoring(s) => &s.source_id,
        }
    }
    pub fn recipe(&self) -> &str {
        match self {
            Self::Reference(s) => &s.recipe,
            Self::Variant(s) => &s.recipe,
            Self::LegacyAuthoring(s) => &s.recipe,
        }
    }
    pub fn model_file(&self) -> &str {
        match self {
            Self::Reference(s) => &s.model_file,
            Self::Variant(s) => &s.model_file,
            Self::LegacyAuthoring(s) => &s.model_file,
        }
    }
}

/// Exact current family + explicit source choice. Never falls back to "base"/first
/// variation (TS `resolve_rig_source`). `catalog` is the shipped catalog (TS reads the
/// global `RigConfig`, which is already this same Rust catalog).
pub fn resolve_rig_source(
    catalog: &Catalog,
    family: &str,
    source_id: &str,
) -> Option<RigSourceSpec> {
    let rig = catalog.by_key(family)?;
    let family_key = rig.skeleton_type.key().to_string();
    if source_id == REFERENCE_SOURCE_ID {
        return Some(RigSourceSpec::Reference(ReferenceSourceSpec {
            family: family_key,
            source_id: REFERENCE_SOURCE_ID.to_string(),
            recipe: RECIPE_TEMPLATE_REBIND.to_string(),
            model_file: rig.model_file.clone(),
            template_file: rig.rig_file.clone(),
            label: format!("{} reference", rig.rig_display_name),
        }));
    }
    if source_id == LEGACY_AUTHORING_SOURCE_ID {
        // Historical authoring did not apply variation playback offsets; preserve the
        // exact former concrete model path even if the current variant is renamed.
        let evidence = historical_evidence(family)?;
        return Some(RigSourceSpec::LegacyAuthoring(LegacyAuthoringSourceSpec {
            family: family_key,
            source_id: LEGACY_AUTHORING_SOURCE_ID.to_string(),
            recipe: RECIPE_LEGACY_AUTHORING.to_string(),
            model_file: evidence.legacy_model.path.to_string(),
            label: format!("{} legacy New Animation (v1)", rig.rig_display_name),
        }));
    }
    if let Some(variation_id) = source_id.strip_prefix(VARIANT_PREFIX) {
        let variation = rig
            .model_variations
            .iter()
            .find(|item| item.name == variation_id)?;
        return Some(RigSourceSpec::Variant(VariantSourceSpec {
            family: family_key,
            source_id: format!("{VARIANT_PREFIX}{}", variation.name),
            recipe: RECIPE_EMBEDDED_SKIN_REPARENT.to_string(),
            variation_id: variation.name.clone(),
            model_file: variation.model_file.clone(),
            label: variation.display_name.clone(),
            expand_arms: variation.expand_arms,
            pelvis_position_scale: variation.pelvis_position_scale,
        }));
    }
    None
}

/// Only selectable current manifest variations plus the two explicit reference/legacy
/// routes (TS `list_rig_sources`). Order: reference, variations (manifest order), legacy.
pub fn list_rig_sources(catalog: &Catalog, family: &str) -> Vec<RigSourceSpec> {
    let Some(rig) = catalog.by_key(family) else {
        return Vec::new();
    };
    let mut ids = vec![REFERENCE_SOURCE_ID.to_string()];
    ids.extend(
        rig.model_variations
            .iter()
            .map(|item| format!("{VARIANT_PREFIX}{}", item.name)),
    );
    ids.push(LEGACY_AUTHORING_SOURCE_ID.to_string());
    let mut out = Vec::new();
    for id in ids {
        if let Some(spec) = resolve_rig_source(catalog, family, &id) {
            out.push(spec);
        }
    }
    out
}

/// Exact observed historical family + hash candidate (TS `HistoricalCandidate`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoricalCandidate {
    pub source: RigSourceSpec,
    pub expected_fingerprint: String,
    pub expected_bone_count: u32,
    pub assets: Vec<AssetRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", content = "candidate", rename_all = "kebab-case")]
pub enum HistoricalResolution {
    Candidate(Box<HistoricalCandidate>),
    UnknownIdentity,
    SourceUnavailable,
}

/// Exact observed historical family + hash only. Unknown/custom saved rigs are not
/// redirected (TS `resolve_historical_rig`).
pub fn resolve_historical_rig(
    catalog: &Catalog,
    family: &str,
    fingerprint: &str,
) -> HistoricalResolution {
    let Some(evidence) = historical_evidence(family) else {
        return HistoricalResolution::UnknownIdentity;
    };
    if fingerprint == evidence.reference_fingerprint {
        // If a future manifest changes the reference path, do not claim new geometry is
        // the historical source.
        return match resolve_rig_source(catalog, family, REFERENCE_SOURCE_ID) {
            Some(RigSourceSpec::Reference(spec))
                if spec.model_file == evidence.reference_model.path
                    && spec.template_file == evidence.reference_template.path =>
            {
                HistoricalResolution::Candidate(Box::new(HistoricalCandidate {
                    source: RigSourceSpec::Reference(spec),
                    expected_fingerprint: fingerprint.to_string(),
                    expected_bone_count: evidence.bone_count,
                    assets: vec![evidence.reference_model, evidence.reference_template],
                }))
            }
            _ => HistoricalResolution::SourceUnavailable,
        };
    }
    if fingerprint == evidence.legacy_fingerprint {
        return match resolve_rig_source(catalog, family, LEGACY_AUTHORING_SOURCE_ID) {
            Some(RigSourceSpec::LegacyAuthoring(spec))
                if spec.model_file == evidence.legacy_model.path =>
            {
                HistoricalResolution::Candidate(Box::new(HistoricalCandidate {
                    source: RigSourceSpec::LegacyAuthoring(spec),
                    expected_fingerprint: fingerprint.to_string(),
                    expected_bone_count: evidence.bone_count,
                    assets: vec![evidence.legacy_model],
                }))
            }
            _ => HistoricalResolution::SourceUnavailable,
        };
    }
    HistoricalResolution::UnknownIdentity
}

/// TS `private_source_choices` refusal: invalid or duplicate private source identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSourceError;

impl std::fmt::Display for PrivateSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RIG_UNAVAILABLE: invalid private source identity")
    }
}

impl std::error::Error for PrivateSourceError {}

fn is_valid_private_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Internal exact map; never turn untrusted MCP IDs into filesystem paths (TS
/// `private_source_choices`). Returns `(id, spec)` in `list_rig_sources` order.
pub fn private_source_choices(
    catalog: &Catalog,
    family: &str,
) -> Result<Vec<(String, RigSourceSpec)>, PrivateSourceError> {
    let mut choices = Vec::new();
    let mut seen = HashSet::new();
    for source in list_rig_sources(catalog, family) {
        let id = match &source {
            RigSourceSpec::Reference(_) => "qa-reference-v1".to_string(),
            RigSourceSpec::LegacyAuthoring(_) => "qa-legacy-authoring-v1".to_string(),
            RigSourceSpec::Variant(spec) => format!("qa-variant-{}", spec.variation_id),
        };
        if !is_valid_private_id(&id) || !seen.insert(id.clone()) {
            return Err(PrivateSourceError);
        }
        choices.push((id, source));
    }
    Ok(choices)
}

/// Bone identity as compared by preflight (TS `AnimationBoneIdentity`; the staged catalog
/// entry's local rest transforms are NOT compared).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoneIdentity {
    pub id: String,
    pub display_name: String,
    pub index: i64,
    pub parent_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRig {
    pub identifier: String,
    pub fingerprint: String,
}

/// `Pick<AnimationDocument, 'rig' | 'bones'>` (TS preflight input).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDocument {
    pub rig: SavedRig,
    pub bones: Vec<BoneIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedCatalog {
    pub rig: SavedRig,
    pub bones: Vec<BoneIdentity>,
}

/// `StagedHistoricalRig` (TS): the actual prepared source + owned asset digests + the
/// measured live catalog (never supplied by a saved document).
#[derive(Clone, Debug, PartialEq)]
pub struct StagedRig {
    pub source: RigSourceSpec,
    pub asset_digests: BTreeMap<String, String>,
    pub catalog: StagedCatalog,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", content = "candidate", rename_all = "kebab-case")]
pub enum HistoricalPreflight {
    Verified(Box<HistoricalCandidate>),
    UnknownIdentity,
    SourceUnavailable,
    SourceMismatch,
    AssetMismatch,
    LiveIdentityMismatch,
    BoneTopologyMismatch,
}

/// Identity-only preflight for an explicitly selected original rig. Does not open, rewrite
/// or validate the authored document payload. No numeric tolerances, no topology remap, no
/// saved-hash substitution (TS `preflight_historical_rig`).
pub fn preflight_historical_rig(
    catalog: &Catalog,
    saved: &SavedDocument,
    staged: &StagedRig,
) -> HistoricalPreflight {
    let candidate =
        match resolve_historical_rig(catalog, &saved.rig.identifier, &saved.rig.fingerprint) {
            HistoricalResolution::Candidate(candidate) => candidate,
            HistoricalResolution::UnknownIdentity => return HistoricalPreflight::UnknownIdentity,
            HistoricalResolution::SourceUnavailable => {
                return HistoricalPreflight::SourceUnavailable
            }
        };
    let a = &candidate.source;
    let b = &staged.source;
    if a.family() != b.family()
        || a.source_id() != b.source_id()
        || a.recipe() != b.recipe()
        || a.model_file() != b.model_file()
        || (a.source_id() == REFERENCE_SOURCE_ID
            && (b.source_id() != REFERENCE_SOURCE_ID
                || matches!((a, b), (RigSourceSpec::Reference(x), RigSourceSpec::Reference(y)) if x.template_file != y.template_file)))
    {
        return HistoricalPreflight::SourceMismatch;
    }
    if candidate.assets.len() != staged.asset_digests.len()
        || candidate.assets.iter().any(|asset| {
            staged.asset_digests.get(asset.path).map(String::as_str) != Some(asset.sha256)
        })
    {
        return HistoricalPreflight::AssetMismatch;
    }
    if staged.catalog.rig.identifier != saved.rig.identifier
        || staged.catalog.rig.fingerprint != candidate.expected_fingerprint
    {
        return HistoricalPreflight::LiveIdentityMismatch;
    }
    let count = candidate.expected_bone_count as usize;
    if saved.bones.len() != count || staged.catalog.bones.len() != count {
        return HistoricalPreflight::BoneTopologyMismatch;
    }
    for index in 0..count {
        let bone = &saved.bones[index];
        let live = &staged.catalog.bones[index];
        if bone.id != live.id
            || bone.index != index as i64
            || live.index != index as i64
            || bone.parent_id != live.parent_id
            || bone.display_name != live.display_name
        {
            return HistoricalPreflight::BoneTopologyMismatch;
        }
    }
    HistoricalPreflight::Verified(candidate)
}
