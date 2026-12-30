//! Actual Rust byte emission using the independently qualified original
//! exporter curve/metadata/material conventions. No TS serializer is invoked.
use crate::legacy_animation::{legacy_ticks, plan_legacy_curve_rows, LegacyAnimationError};
use crate::legacy_preset::LegacyExportPreset;
use mesh2motion_rust_fork_desktop_fbx::export::{
    self, ExportMorphShape, ExportScene, PreparedClipCurves, PreparedCurveRows,
    PreparedMorphCurveRows,
};
#[derive(Debug)]
pub enum LegacyWriterError {
    Curve(LegacyAnimationError),
    Codec(export::ExportError),
}
pub fn encode_legacy_scene(
    scene: ExportScene,
    preset: LegacyExportPreset,
) -> Result<Vec<u8>, LegacyWriterError> {
    encode_editor_curve_modes(scene, preset, None)
}

/// Explicit uniform per-channel STEP versus legacy Euler-linear encoding.
pub fn encode_editor_curve_modes(
    scene: ExportScene,
    preset: LegacyExportPreset,
    step_modes: Option<&[Vec<bool>]>,
) -> Result<Vec<u8>, LegacyWriterError> {
    encode_editor_curve_modes_with_morphs(scene, preset, step_modes, None)
}
pub fn encode_editor_curve_modes_with_morphs(
    scene: ExportScene,
    preset: LegacyExportPreset,
    step_modes: Option<&[Vec<bool>]>,
    morphs: Option<&[Vec<ExportMorphShape>]>,
) -> Result<Vec<u8>, LegacyWriterError> {
    encode_editor_curve_modes_with_animated_morphs(scene, preset, step_modes, morphs, None)
}
pub fn encode_editor_curve_modes_with_animated_morphs(
    mut scene: ExportScene,
    preset: LegacyExportPreset,
    step_modes: Option<&[Vec<bool>]>,
    morphs: Option<&[Vec<ExportMorphShape>]>,
    animated: Option<&[Vec<PreparedMorphCurveRows>]>,
) -> Result<Vec<u8>, LegacyWriterError> {
    if step_modes.is_some_and(|m| {
        m.len() != scene.clips.len()
            || m.iter()
                .zip(&scene.clips)
                .any(|(m, c)| m.len() != c.tracks.len())
    }) {
        return Err(LegacyWriterError::Curve(
            LegacyAnimationError::InvalidExtent,
        ));
    }
    scene.source_metadata = Some(preset.metadata());
    let mut clips = Vec::with_capacity(scene.clips.len());
    for (ci, clip) in scene.clips.iter().enumerate() {
        let stop = legacy_ticks(clip.duration_s).map_err(LegacyWriterError::Curve)?;
        let mut tracks = Vec::with_capacity(clip.tracks.len());
        for (ti, track) in clip.tracks.iter().enumerate() {
            let rows = plan_legacy_curve_rows(track.property, &track.times, &track.values)
                .map_err(LegacyWriterError::Curve)?;
            tracks.push(PreparedCurveRows {
                ticks: rows.ticks,
                axes: rows.axes,
                step: step_modes.is_some_and(|m| m[ci][ti]),
            });
        }
        clips.push(PreparedClipCurves { stop, tracks });
    }
    if let Some(animated) = animated {
        let morphs = morphs.ok_or(LegacyWriterError::Curve(
            LegacyAnimationError::InvalidExtent,
        ))?;
        export::export_with_prepared_curves_and_animated_morphs(&scene, &clips, morphs, animated)
    } else if let Some(morphs) = morphs {
        export::export_with_prepared_curves_and_morphs(&scene, &clips, morphs)
    } else {
        export::export_with_prepared_curves(&scene, &clips)
    }
    .map_err(LegacyWriterError::Codec)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_material::{
        legacy_export_maps, legacy_material_properties, MaterialObservation,
    };
    use mesh2motion_rust_fork_desktop_fbx::{
        export::{
            ExportBone, ExportClip, ExportMaterial, ExportMesh, ExportTrack, ExportTrackTarget,
        },
        TrackProperty,
    };
    const ID: [f64; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    fn empty() -> ExportScene {
        ExportScene {
            bones: vec![],
            ancestors: vec![],
            meshes: vec![],
            materials: vec![],
            textures: vec![],
            pose_gaps: vec![],
            clips: vec![],
            source_metadata: None,
        }
    }
    #[derive(serde::Deserialize)]
    struct Input {
        tracks: Vec<Track>,
    }
    #[derive(serde::Deserialize)]
    struct Track {
        property: String,
        times: Vec<f64>,
        values: Vec<f64>,
    }
    #[test]
    fn emit_real_legacy_curve_and_material_receipts() {
        let Some(dir) = std::env::var_os("M2M_FBX_LEGACY_WRITER_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let input: Input =
            serde_json::from_slice(&std::fs::read(dir.join("animation-input.json")).unwrap())
                .unwrap();
        let mut scene = empty();
        scene.bones.push(ExportBone {
            name: "ProbeBone".into(),
            parent: None,
            to_parent: ID,
            to_world: ID,
        });
        let tracks = input
            .tracks
            .into_iter()
            .map(|t| ExportTrack {
                target: ExportTrackTarget::Bone(0),
                property: match t.property.as_str() {
                    "quaternion" => TrackProperty::Quaternion,
                    "position" => TrackProperty::Position,
                    "scale" => TrackProperty::Scale,
                    _ => panic!(),
                },
                times: t.times,
                values: t.values,
            })
            .collect();
        scene.clips.push(ExportClip {
            name: "LegacyOracle".into(),
            duration_s: 0.2,
            tracks,
        });
        let bytes = encode_legacy_scene(scene, LegacyExportPreset::Unity).unwrap();
        std::fs::write(dir.join("rust-animation.fbx"), bytes).unwrap();
        let mut scene = empty();
        let materials: Vec<MaterialObservation> =
            serde_json::from_slice(&std::fs::read(dir.join("material-input.json")).unwrap())
                .unwrap();
        for (i, (m, name)) in materials
            .iter()
            .zip(["PBR", "Phong", "Basic", "Opaque"])
            .enumerate()
        {
            scene.materials.push(ExportMaterial {
                name: name.into(),
                shading_model: "Phong".into(),
                maps: legacy_export_maps(&legacy_material_properties(m).unwrap()),
                textures: vec![],
            });
            scene.meshes.push(ExportMesh {
                name: format!("Mesh{i}"),
                parent: None,
                corners: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                corner_normals: vec![],
                color_set: None,
                tangent_frame: None,
                uv_sets: vec![],
                clusters: vec![],
                node_transform: ID,
                materials: vec![i],
                face_material: vec![],
            });
        }
        let bytes = encode_legacy_scene(scene, LegacyExportPreset::Unity).unwrap();
        std::fs::write(dir.join("rust-material.fbx"), bytes).unwrap();
    }
}
