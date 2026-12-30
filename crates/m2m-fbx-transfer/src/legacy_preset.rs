//! Preserve the two actual desktop FBX export options. Legacy exporter uses
//! header-only axes/units (bakeSpaceTransform=false); these are deliberate
//! compatibility modes, not canonical metres or an inferred reorientation.
use mesh2motion_rust_fork_desktop_fbx::SourceMetadata;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyExportPreset {
    Unity,
    Unreal,
}
impl LegacyExportPreset {
    pub const fn metadata(self) -> SourceMetadata {
        let (up_axis, front_axis, front_axis_sign, coord_axis, coord_axis_sign) = match self {
            Self::Unity => (1, 2, 1, 0, 1),
            Self::Unreal => (2, 0, -1, 1, -1),
        };
        SourceMetadata {
            up_axis,
            up_axis_sign: 1,
            front_axis,
            front_axis_sign,
            coord_axis,
            coord_axis_sign,
            time_mode: 11,
            custom_frame_rate: 24.,
            unit_scale_factor: 1.,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_original_header_preset_oracle() {
        if let Some(dir) = std::env::var_os("M2M_FBX_PRESET_ORACLE") {
            let dir = std::path::PathBuf::from(dir);
            for (name, preset) in [
                ("unity", LegacyExportPreset::Unity),
                ("unreal", LegacyExportPreset::Unreal),
            ] {
                let bytes = std::fs::read(dir.join(format!("{name}.fbx"))).unwrap();
                let actual = mesh2motion_rust_fork_desktop_fbx::raw_settings::read_global_settings(&bytes).unwrap();
                let wanted = preset.metadata();
                assert_eq!(
                    [actual.up_axis,actual.up_axis_sign,actual.front_axis,actual.front_axis_sign,actual.coord_axis,actual.coord_axis_sign,actual.time_mode],
                    [wanted.up_axis,wanted.up_axis_sign,wanted.front_axis,wanted.front_axis_sign,wanted.coord_axis,wanted.coord_axis_sign,wanted.time_mode]
                );
                assert_eq!(actual.unit_scale_factor, wanted.unit_scale_factor);
                assert_eq!(actual.custom_frame_rate, wanted.custom_frame_rate);
            }
        }
    }
}
