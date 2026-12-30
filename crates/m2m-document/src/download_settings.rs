//! Pure download/export settings contract — M2M-035 ledger row 59
//! (`lib/processes/export-to-file/DownloadSettings.ts`).
//!
//! Frozen oracle: `coordination/reports/M2M-035-DOWNLOAD-SETTINGS/
//! FROZEN_ORACLE_DOWNLOAD_SETTINGS_20261227.json` — a jsdom capture of the ACTUAL
//! TS class (vitest jsdom env): enum wire values + declaration order, first-value
//! defaults, `fbx_export_axis_overrides`, valid/invalid/wrong-name radio semantics
//! with exact event names and camelCase detail keys, per-skeleton reset, human-only
//! bone-naming visibility across all 11 skeleton wires, FBX-section visibility
//! linkage and popup/aria transitions.
//!
//! Adapter-only (documented, not ported): DOM queries, popup event listeners,
//! radio group wiring, CustomEvent dispatch. The DOM element ids and radio names
//! are mirrored by [`SettingsField::from_radio_name`] so the adapter maps 1:1.

/// Bone naming structure (TS `BoneNamingStructure`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BoneNamingStructure {
    Default,
    Mixamo,
}

impl BoneNamingStructure {
    /// Wire values in DECLARATION order — `Object.values` order defines the default
    /// (first value), per the frozen oracle.
    pub const WIRE_VALUES: &'static [&'static str] = &["default", "mixamo"];

    pub const DEFAULT: Self = Self::Default;

    pub fn from_wire(wire: &str) -> Option<Self> {
        match wire {
            "default" => Some(Self::Default),
            "mixamo" => Some(Self::Mixamo),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Mixamo => "mixamo",
        }
    }
}

/// Export contents (TS `ExportContents`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ExportContents {
    Full,
    Skeleton,
}

impl ExportContents {
    pub const WIRE_VALUES: &'static [&'static str] = &["full", "skeleton"];

    pub const DEFAULT: Self = Self::Full;

    pub fn from_wire(wire: &str) -> Option<Self> {
        match wire {
            "full" => Some(Self::Full),
            "skeleton" => Some(Self::Skeleton),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Skeleton => "skeleton",
        }
    }
}

/// Export format (TS `ExportFormat`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ExportFormat {
    Glb,
    Fbx,
}

impl ExportFormat {
    pub const WIRE_VALUES: &'static [&'static str] = &["glb", "fbx"];

    pub const DEFAULT: Self = Self::Glb;

    pub fn from_wire(wire: &str) -> Option<Self> {
        match wire {
            "glb" => Some(Self::Glb),
            "fbx" => Some(Self::Fbx),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Fbx => "fbx",
        }
    }
}

/// FBX export preset (TS `FbxExportPreset`). The TS source has `blender`, `threejs`
/// and `maya` COMMENTED OUT — the closed enum excludes them, matching the oracle
/// (the TS runtime returns `{}` for those arbitrary strings, same as any non-Unity
/// value; the Rust enum cannot even represent them).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum FbxExportPreset {
    Unreal,
    Unity,
}

impl FbxExportPreset {
    pub const WIRE_VALUES: &'static [&'static str] = &["unreal", "unity"];

    pub const DEFAULT: Self = Self::Unreal;

    pub fn from_wire(wire: &str) -> Option<Self> {
        match wire {
            "unreal" => Some(Self::Unreal),
            "unity" => Some(Self::Unity),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Unreal => "unreal",
            Self::Unity => "unity",
        }
    }
}

/// TS `fbx_export_axis_overrides`: the Unity preset writes `FrontAxisSign/CoordAxisSign
/// = -1` (a 180° turn in Unity); the exporter needs `axisForward: '-Z'` (Maya/Mixamo
/// header). Oracle: unity → `{axisForward:'-Z'}`, unreal/blender/'' → `{}`.
/// `None` mirrors the absent optional key.
pub fn fbx_export_axis_overrides(preset: FbxExportPreset) -> Option<&'static str> {
    match preset {
        FbxExportPreset::Unity => Some("-Z"),
        FbxExportPreset::Unreal => None,
    }
}

/// The four radio groups (TS group names / event names / detail keys).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SettingsField {
    BoneNamingStructure,
    ExportContents,
    ExportFormat,
    FbxExportPreset,
}

impl SettingsField {
    /// Maps a radio `name` attribute to its field. Unknown names yield `None` —
    /// the TS change listeners ignore them (oracle wrong-name case: no state
    /// change, no event).
    pub fn from_radio_name(name: &str) -> Option<Self> {
        match name {
            "bone-naming-structure" => Some(Self::BoneNamingStructure),
            "export-contents" => Some(Self::ExportContents),
            "export-format" => Some(Self::ExportFormat),
            "fbx-export-preset" => Some(Self::FbxExportPreset),
            _ => None,
        }
    }

    pub fn radio_name(self) -> &'static str {
        match self {
            Self::BoneNamingStructure => "bone-naming-structure",
            Self::ExportContents => "export-contents",
            Self::ExportFormat => "export-format",
            Self::FbxExportPreset => "fbx-export-preset",
        }
    }

    /// TS `CustomEvent` name dispatched on every handled change (valid OR invalid).
    pub fn event_name(self) -> &'static str {
        match self {
            Self::BoneNamingStructure => "bone-naming-structure-changed",
            Self::ExportContents => "export-contents-changed",
            Self::ExportFormat => "export-format-changed",
            Self::FbxExportPreset => "fbx-export-preset-changed",
        }
    }

    /// TS event `detail` key (camelCase — oracle-verified).
    pub fn detail_key(self) -> &'static str {
        match self {
            Self::BoneNamingStructure => "boneNamingStructure",
            Self::ExportContents => "exportContents",
            Self::ExportFormat => "exportFormat",
            Self::FbxExportPreset => "fbxExportPreset",
        }
    }
}

/// Pure mirror of the TS `DownloadSettings` private selection state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadSettingsState {
    pub bone_naming_structure: BoneNamingStructure,
    pub export_contents: ExportContents,
    pub export_format: ExportFormat,
    pub fbx_export_preset: FbxExportPreset,
}

/// The `<field>-changed` event TS dispatches, with the effective wire value
/// (the detail payload). Returned even for invalid radio values (which reset
/// the field to its default — oracle-verified).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeEvent {
    pub name: &'static str,
    pub detail_key: &'static str,
    pub value: &'static str,
}

impl DownloadSettingsState {
    /// TS first-value defaults (`get_first_enum_value` = `Object.values[0]`).
    /// Oracle: default / full / glb / unreal.
    pub fn defaults() -> Self {
        Self {
            bone_naming_structure: BoneNamingStructure::DEFAULT,
            export_contents: ExportContents::DEFAULT,
            export_format: ExportFormat::DEFAULT,
            fbx_export_preset: FbxExportPreset::DEFAULT,
        }
    }

    /// TS `update_download_settings_ui_visibility` reset: ALL FOUR fields return
    /// to defaults on every skeleton type (oracle: 11/11 cases).
    pub fn reset_to_defaults(&mut self) {
        *self = Self::defaults();
    }

    /// TS radio change handler semantics: a valid wire value is applied; an invalid
    /// one resets THAT field to its default. The event is dispatched either way.
    pub fn apply_radio_value(&mut self, field: SettingsField, wire: &str) -> ChangeEvent {
        let value: &'static str = match field {
            SettingsField::BoneNamingStructure => {
                self.bone_naming_structure =
                    BoneNamingStructure::from_wire(wire).unwrap_or(BoneNamingStructure::DEFAULT);
                self.bone_naming_structure.wire()
            }
            SettingsField::ExportContents => {
                self.export_contents =
                    ExportContents::from_wire(wire).unwrap_or(ExportContents::DEFAULT);
                self.export_contents.wire()
            }
            SettingsField::ExportFormat => {
                self.export_format = ExportFormat::from_wire(wire).unwrap_or(ExportFormat::DEFAULT);
                self.export_format.wire()
            }
            SettingsField::FbxExportPreset => {
                self.fbx_export_preset =
                    FbxExportPreset::from_wire(wire).unwrap_or(FbxExportPreset::DEFAULT);
                self.fbx_export_preset.wire()
            }
        };
        ChangeEvent {
            name: field.event_name(),
            detail_key: field.detail_key(),
            value,
        }
    }
}

/// TS `update_download_settings_ui_visibility`: the bone-naming section is
/// HUMAN-ONLY (`skeleton_type === SkeletonType.Human`, wire `'human'`). Oracle:
/// human → visible; all 10 other skeleton wires (fox, bird, dragon, kaiju,
/// spider, snake, fish, horse, error, none) → hidden.
pub fn bone_naming_section_visible(skeleton_type_wire: &str) -> bool {
    skeleton_type_wire == "human"
}

/// TS `update_fbx_preset_ui_visibility`: the FBX preset section shows only when
/// the export format is FBX (oracle: glb → hidden, fbx → shown).
pub fn fbx_preset_section_hidden(export_format: ExportFormat) -> bool {
    export_format != ExportFormat::Fbx
}

/// TS popup toggle (`set_popup_visibility(panel.hidden !== false)`): an open
/// panel closes, a closed panel opens; `aria-expanded` mirrors visibility.
/// Returns `(panel_hidden, aria_expanded)`. A missing panel counts as hidden
/// (TS `undefined !== false` → show) — the adapter resolves that null case.
pub fn toggle_popup(panel_hidden: bool) -> (bool, &'static str) {
    let new_hidden = !panel_hidden;
    (new_hidden, if new_hidden { "false" } else { "true" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Oracle: enum wire values + declaration order (Object.entries).
    #[test]
    fn enum_wire_values_match_oracle_exactly() {
        assert_eq!(BoneNamingStructure::WIRE_VALUES, &["default", "mixamo"]);
        assert_eq!(ExportContents::WIRE_VALUES, &["full", "skeleton"]);
        assert_eq!(ExportFormat::WIRE_VALUES, &["glb", "fbx"]);
        assert_eq!(FbxExportPreset::WIRE_VALUES, &["unreal", "unity"]);
        for wire in BoneNamingStructure::WIRE_VALUES {
            assert!(BoneNamingStructure::from_wire(wire).is_some());
        }
        assert_eq!(BoneNamingStructure::from_wire("garbage"), None);
        assert_eq!(ExportContents::from_wire("GARBAGE"), None);
        assert_eq!(ExportFormat::from_wire(""), None);
        assert_eq!(
            FbxExportPreset::from_wire("blender"),
            None,
            "commented-out preset stays unrepresentable"
        );
    }

    /// Oracle: fresh-instance defaults = first enum values.
    #[test]
    fn defaults_are_first_enum_values() {
        let defaults = DownloadSettingsState::defaults();
        assert_eq!(defaults.bone_naming_structure.wire(), "default");
        assert_eq!(defaults.export_contents.wire(), "full");
        assert_eq!(defaults.export_format.wire(), "glb");
        assert_eq!(defaults.fbx_export_preset.wire(), "unreal");
    }

    /// Oracle: unity → {axisForward:'-Z'}; unreal → {}.
    #[test]
    fn axis_overrides_match_oracle() {
        assert_eq!(
            fbx_export_axis_overrides(FbxExportPreset::Unity),
            Some("-Z")
        );
        assert_eq!(fbx_export_axis_overrides(FbxExportPreset::Unreal), None);
    }

    /// Oracle: valid radio values set the field and dispatch the exact event.
    #[test]
    fn valid_radio_changes_set_state_and_fire_exact_events() {
        let mut state = DownloadSettingsState::defaults();
        let event = state.apply_radio_value(SettingsField::BoneNamingStructure, "mixamo");
        assert_eq!(state.bone_naming_structure, BoneNamingStructure::Mixamo);
        assert_eq!(event.name, "bone-naming-structure-changed");
        assert_eq!(event.detail_key, "boneNamingStructure");
        assert_eq!(event.value, "mixamo");

        let event = state.apply_radio_value(SettingsField::ExportContents, "skeleton");
        assert_eq!(state.export_contents, ExportContents::Skeleton);
        assert_eq!(event.name, "export-contents-changed");
        assert_eq!(event.detail_key, "exportContents");
        assert_eq!(event.value, "skeleton");

        let event = state.apply_radio_value(SettingsField::ExportFormat, "fbx");
        assert_eq!(state.export_format, ExportFormat::Fbx);
        assert_eq!(event.name, "export-format-changed");
        assert_eq!(event.detail_key, "exportFormat");
        assert_eq!(event.value, "fbx");

        let event = state.apply_radio_value(SettingsField::FbxExportPreset, "unity");
        assert_eq!(state.fbx_export_preset, FbxExportPreset::Unity);
        assert_eq!(event.name, "fbx-export-preset-changed");
        assert_eq!(event.detail_key, "fbxExportPreset");
        assert_eq!(event.value, "unity");
    }

    /// Oracle: invalid radio value resets THAT field to default and still fires
    /// the event with the default value.
    #[test]
    fn invalid_radio_value_resets_to_default_and_fires_event() {
        let mut state = DownloadSettingsState::defaults();
        state.apply_radio_value(SettingsField::BoneNamingStructure, "mixamo");
        let event = state.apply_radio_value(
            SettingsField::BoneNamingStructure,
            "garbage-not-an-enum-value",
        );
        assert_eq!(state.bone_naming_structure, BoneNamingStructure::Default);
        assert_eq!(event.name, "bone-naming-structure-changed");
        assert_eq!(event.value, "default");
        // Other fields untouched.
        assert_eq!(state.export_contents, ExportContents::Full);
        assert_eq!(state.export_format, ExportFormat::Glb);
        assert_eq!(state.fbx_export_preset, FbxExportPreset::Unreal);
    }

    /// Oracle: a radio with an unknown group name is ignored (no field mapping).
    #[test]
    fn wrong_radio_name_is_ignored() {
        assert_eq!(SettingsField::from_radio_name("some-other-group"), None);
        assert_eq!(
            SettingsField::from_radio_name("bone-naming-structure"),
            Some(SettingsField::BoneNamingStructure)
        );
        assert_eq!(
            SettingsField::from_radio_name("export-contents"),
            Some(SettingsField::ExportContents)
        );
        assert_eq!(
            SettingsField::from_radio_name("export-format"),
            Some(SettingsField::ExportFormat)
        );
        assert_eq!(
            SettingsField::from_radio_name("fbx-export-preset"),
            Some(SettingsField::FbxExportPreset)
        );
    }

    /// Oracle: update_download_settings_ui_visibility resets ALL fields for
    /// every skeleton type (11/11 cases identical reset).
    #[test]
    fn reset_to_defaults_covers_every_skeleton_case() {
        let mut state = DownloadSettingsState::defaults();
        state.apply_radio_value(SettingsField::BoneNamingStructure, "mixamo");
        state.apply_radio_value(SettingsField::ExportContents, "skeleton");
        state.apply_radio_value(SettingsField::ExportFormat, "fbx");
        state.apply_radio_value(SettingsField::FbxExportPreset, "unity");
        state.reset_to_defaults();
        assert_eq!(state, DownloadSettingsState::defaults());
    }

    /// Oracle: bone-naming section visible for 'human' ONLY — all 10 other
    /// skeleton wires hidden (including 'error' and 'none').
    #[test]
    fn bone_naming_visibility_is_human_only() {
        assert!(bone_naming_section_visible("human"));
        for wire in [
            "fox", "bird", "dragon", "kaiju", "spider", "snake", "fish", "horse", "error", "none",
        ] {
            assert!(
                !bone_naming_section_visible(wire),
                "{wire} must not show bone naming"
            );
        }
        assert!(!bone_naming_section_visible(""));
        assert!(
            !bone_naming_section_visible("HUMAN"),
            "exact wire equality, no case folding"
        );
    }

    /// Oracle: FBX preset section hidden unless format is fbx.
    #[test]
    fn fbx_section_visibility_tracks_format() {
        assert!(fbx_preset_section_hidden(ExportFormat::Glb));
        assert!(!fbx_preset_section_hidden(ExportFormat::Fbx));
    }

    /// Oracle: popup toggle transitions (open/close) with aria-expanded mirroring.
    #[test]
    fn popup_toggle_transitions_match_oracle() {
        // Closed → open: panel shown, aria 'true'.
        assert_eq!(toggle_popup(true), (false, "true"));
        // Open → close: panel hidden, aria 'false'.
        assert_eq!(toggle_popup(false), (true, "false"));
    }
}
