//! Immutable static catalog projection and native bundled-model lookup.
//! This is not a live rig, a native-renderer capability verdict, an arbitrary
//! import path resolver, or a store for application selection. No I/O.
use crate::{
    bundled_catalog, relative_path, Catalog, CatalogError, HandSkeletonType, ReferenceModel,
    RigEntry, SkeletonType,
};
use serde::Serialize;
use std::sync::OnceLock;

const STATIC_CATALOG_SCHEMA: &str = "m2m-static-rig-catalog/v1";
static SHIPPED_CATALOG: OnceLock<Result<Catalog, CatalogError>> = OnceLock::new();

/// One trusted immutable compiled catalog per native process. The exact
/// construction result (including refusal) is cached, never reconstructed
/// from mutable UI state or silently replaced by an unrelated default.
pub fn shipped_static_catalog() -> Result<&'static Catalog, &'static CatalogError> {
    SHIPPED_CATALOG.get_or_init(bundled_catalog).as_ref()
}

/// Static source configuration only, suitable for a private read-only native
/// bridge and eventual generated browser artifact. Borrow from the one catalog.
/// No live bone ids, fingerprint, active rig, selection or renderer eligibility.
#[derive(Debug, Serialize)]
pub struct StaticCatalogSnapshot<'a> {
    pub schema: &'static str,
    pub manifest_version: u32,
    pub manifest_generated: &'a str,
    pub skeleton_types: [SkeletonType; 11],
    pub hand_types: [HandSkeletonType; 4],
    pub entries: &'a [RigEntry],
    pub reference_models: &'a [ReferenceModel],
}

/// Native physical model identity derived from an admitted static catalog row.
/// The path is relative, not a local filesystem path supplied by a caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeModelSpec<'a> {
    pub family: SkeletonType,
    pub asset_id: &'a str,
    pub model_file: &'a str,
    pub relative_to_assets: &'a str,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeModelError {
    UnknownFamily,
    UnknownAsset,
    InvalidModelPath,
}

/// Existing static MCP snapshot rig summary, not the live rig.catalog.get
/// result. Derived without storing another catalog.
#[derive(Debug, Serialize)]
pub struct StaticRigSummary<'a> {
    pub key: SkeletonType,
    pub display_name: &'a str,
    pub model_asset: &'a str,
    pub rig_asset: &'a str,
    pub animation_assets: Vec<&'a str>,
}

fn model_spec(rig: &RigEntry) -> Result<NativeModelSpec<'_>, NativeModelError> {
    let relative_to_assets = rig
        .model_file
        .strip_prefix("assets/")
        .ok_or(NativeModelError::InvalidModelPath)?;
    let (first, rest) = relative_to_assets
        .split_once('/')
        .ok_or(NativeModelError::InvalidModelPath)?;
    // Preserve the actual manifest path, not assume a synthesized model.glb.
    // The existing installed/QA roots consume this relative path only after
    // the matched catalog identity checks.
    if first != rig.manifest_key || !relative_path(relative_to_assets) || !rest.ends_with(".glb") {
        return Err(NativeModelError::InvalidModelPath);
    }
    Ok(NativeModelSpec {
        family: rig.skeleton_type,
        asset_id: rig.manifest_key.as_str(),
        model_file: rig.model_file.as_str(),
        relative_to_assets,
    })
}

impl Catalog {
    pub fn static_snapshot(&self) -> StaticCatalogSnapshot<'_> {
        StaticCatalogSnapshot {
            schema: STATIC_CATALOG_SCHEMA,
            manifest_version: self.manifest_version,
            manifest_generated: &self.manifest_generated,
            skeleton_types: SkeletonType::ALL,
            hand_types: HandSkeletonType::ALL,
            entries: &self.entries,
            reference_models: &self.reference_models,
        }
    }

    /// The host wire/UI family domain: fish, NOT shark.
    pub fn native_model_for_family(
        &self,
        family_key: &str,
    ) -> Result<NativeModelSpec<'_>, NativeModelError> {
        model_spec(
            self.by_key(family_key)
                .ok_or(NativeModelError::UnknownFamily)?,
        )
    }

    /// The renderer physical asset domain: shark, NOT fish.
    pub fn native_model_for_asset(
        &self,
        asset_id: &str,
    ) -> Result<NativeModelSpec<'_>, NativeModelError> {
        model_spec(
            self.by_asset_key(asset_id)
                .ok_or(NativeModelError::UnknownAsset)?,
        )
    }

    /// Historical renderer status order can be derived from the exact current
    /// family order, but a caller must apply its independent qualification/
    /// capabilities policy before advertising renderer support.
    pub fn family_keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|rig| rig.skeleton_type.key())
    }

    pub fn static_rig_summaries(&self) -> impl Iterator<Item = StaticRigSummary<'_>> + '_ {
        self.entries.iter().map(|rig| StaticRigSummary {
            key: rig.skeleton_type,
            display_name: &rig.rig_display_name,
            model_asset: &rig.model_file,
            rig_asset: &rig.rig_file,
            animation_assets: rig
                .animations
                .iter()
                .map(|animation| animation.file.as_str())
                .collect(),
        })
    }
}
