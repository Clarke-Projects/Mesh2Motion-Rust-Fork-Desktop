//! Actual bundled animation display processing. Preserve user-approved Bow
//! contact and the same original Rust-owned clean/warp kernels for every
//! native variation. Hash the exact in-memory GLB bytes passed to the parser.
use m2m_document::animation_utility::{
    apply_arm_extension_warp, apply_position_tracking_bone_scale,
    apply_skeleton_scale_to_position_keyframes, clean_track_data, AnimationClip, KeyframeTrack,
};
use m2m_retarget_map::bow_contact_profiles;
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    ChannelTrack, Interpolation, NodeTrack, SkinnedRig,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayAdjustment {
    pub source_id: String,
    pub variant_id: Option<String>,
    pub tracking_bone: String,
    pub arm_warp: f64,
    pub pelvis_scale: f64,
}
pub fn sha(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn load_display(
    model: &[u8],
    source: &[u8],
    adjustment: &DisplayAdjustment,
) -> Result<SkinnedRig, String> {
    let mut rig = SkinnedRig::load_bytes(model, None).map_err(|e| e.to_string())?;
    rig.animation = Some(animation_display(source, &sha(model), adjustment)?);
    Ok(rig)
}
/// Source-owned display correction over only animation data; don't re-read
/// geometry or upload textures when the active clip changes.
pub fn animation_display(
    source: &[u8],
    model_sha: &str,
    adjustment: &DisplayAdjustment,
) -> Result<mesh2motion_rust_fork_desktop_wgpu_renderer::Animation, String> {
    process_animation(
        source,
        &adjustment.tracking_bone,
        1.,
        Some((model_sha, adjustment)),
    )
}

/// Installed Weight Paint Test's AnimationLoader cleans tracks and scales
/// translations by the fitted skeleton scale. It does not apply the Explore
/// arm, Bow-contact or pelvis adjustments to this temporary test.
pub(crate) fn weight_test_animation(
    source: &[u8],
    tracking_bone: &str,
    fitted_scale: f64,
) -> Result<mesh2motion_rust_fork_desktop_wgpu_renderer::Animation, String> {
    if !fitted_scale.is_finite() || fitted_scale <= 0. {
        return Err("Invalid fitted skeleton scale for weight test".into());
    }
    process_animation(source, tracking_bone, fitted_scale, None)
}

fn process_animation(
    source: &[u8],
    tracking_bone: &str,
    fitted_scale: f64,
    explore: Option<(&str, &DisplayAdjustment)>,
) -> Result<mesh2motion_rust_fork_desktop_wgpu_renderer::Animation, String> {
    let glb = m2m_glb::parse_glb(source).map_err(|e| e.to_string())?;
    let clip_name = glb.json()["animations"][0]["name"]
        .as_str()
        .ok_or("Bundled animation name missing")?;
    let mut clip = SkinnedRig::animation_from_bytes(source)
        .map_err(|e| e.to_string())?
        .ok_or("Bundled animation missing")?;
    let mut tracks = BTreeMap::<String, KeyframeTrack>::new();
    let mut modes = HashMap::<String, Interpolation>::new();
    for (name, node) in &clip.tracks {
        macro_rules! read_track {
            ($field:ident,$property:literal) => {
                if let Some(t) = &node.$field {
                    let n = format!("{name}.{}", $property);
                    modes.insert(n.clone(), t.interpolation);
                    tracks.insert(
                        n.clone(),
                        KeyframeTrack {
                            name: n,
                            times: t.times.clone(),
                            values: t.values.iter().flatten().copied().collect(),
                        },
                    );
                }
            };
        }
        read_track!(rotations, "quaternion");
        read_track!(translations, "position");
        read_track!(scales, "scale");
    }
    let mut display = AnimationClip {
        name: clip_name.into(),
        duration: f64::from(clip.duration),
        tracks: tracks.into_values().collect(),
    };
    clean_track_data(std::slice::from_mut(&mut display), Some(tracking_bone));
    apply_skeleton_scale_to_position_keyframes(std::slice::from_mut(&mut display), fitted_scale);
    if let Some((model_sha, adjustment)) = explore {
        apply_arm_extension_warp(std::slice::from_mut(&mut display), adjustment.arm_warp);
        if let Some(variant) = &adjustment.variant_id {
            if adjustment.source_id == bow_contact_profiles::SOURCE_ID {
                if let Some(profile) = bow_contact_profiles::profile(
                    &adjustment.source_id,
                    &sha(source),
                    variant,
                    model_sha,
                    adjustment.arm_warp,
                    display.duration,
                ) {
                    for (i, name) in profile.track_names.iter().enumerate() {
                        let track = display
                            .tracks
                            .iter_mut()
                            .find(|t| t.name == *name)
                            .ok_or("Bow profile track binding mismatch")?;
                        track.times = profile.times.clone();
                        track.values = profile.tracks[i].clone();
                        modes.insert((*name).into(), Interpolation::Linear);
                    }
                }
            }
        }
        apply_position_tracking_bone_scale(
            std::slice::from_mut(&mut display),
            Some(&adjustment.tracking_bone),
            adjustment.pelvis_scale,
        );
    }
    let mut next = HashMap::<String, NodeTrack>::new();
    for track in display.tracks {
        let (name, property) = track.name.rsplit_once('.').ok_or("Invalid track name")?;
        let node = next.entry(name.into()).or_insert_with(|| NodeTrack {
            rotations: None,
            translations: None,
            scales: None,
        });
        let interpolation = *modes
            .get(&track.name)
            .ok_or("Missing source interpolation")?;
        match property {
            "quaternion" => {
                let (v, rest) = track.values.as_chunks::<4>();
                if !rest.is_empty() || v.len() != track.times.len() {
                    return Err("Quaternion track size".into());
                }
                node.rotations = Some(ChannelTrack {
                    times: track.times,
                    values: v.to_vec(),
                    interpolation,
                });
            }
            "position" | "scale" => {
                let (v, rest) = track.values.as_chunks::<3>();
                if !rest.is_empty() || v.len() != track.times.len() {
                    return Err("Vector track size".into());
                }
                let value = Some(ChannelTrack {
                    times: track.times,
                    values: v.to_vec(),
                    interpolation,
                });
                if property == "position" {
                    node.translations = value;
                } else {
                    node.scales = value;
                }
            }
            _ => return Err("Unknown display track property".into()),
        }
    }
    clip.tracks = next;
    Ok(clip)
}

#[cfg(test)]
mod weight_test_source_tests {
    use super::*;
    use crate::catalog::Assets;
    use m2m_rig_catalog::SkeletonType;
    #[test]
    fn actual_weight_test_catalog_and_fitted_source_channels() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let assets = Assets::open(&root).unwrap();
        let mut count = 0;
        let mut position_samples = 0;
        for family in SkeletonType::ALL
            .into_iter()
            .filter(|v| !matches!(v, SkeletonType::Error | SkeletonType::None))
        {
            let options = assets.weight_test_animations(family);
            assert_eq!(options.len(), 4, "{family:?}");
            let unique = options
                .iter()
                .map(|c| &c.file)
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(unique.len(), 4);
            let tracking = assets.rig(family).position_tracking_bone_name.as_str();
            for clip in options {
                assert_ne!(clip.name, "Rest Pose");
                let bytes = std::fs::read(assets.path(&clip.file).unwrap()).unwrap();
                let raw = SkinnedRig::animation_from_bytes(&bytes).unwrap().unwrap();
                let normal = weight_test_animation(&bytes, tracking, 1.).unwrap();
                let scaled = weight_test_animation(&bytes, tracking, 1.25).unwrap();
                assert_eq!(normal.duration, raw.duration);
                assert_eq!(normal.duration, scaled.duration);
                assert_eq!(normal.tracks.len(), scaled.tracks.len());
                for (name, node) in &normal.tracks {
                    let before = &raw.tracks[name];
                    let after = &scaled.tracks[name];
                    if let Some(q) = &node.rotations {
                        assert_eq!(q.values, before.rotations.as_ref().unwrap().values);
                        assert_eq!(q.values, after.rotations.as_ref().unwrap().values);
                    }
                    if let Some(t) = &node.translations {
                        let scaled = after.translations.as_ref().unwrap();
                        assert_eq!(t.times, scaled.times);
                        for (a, b) in t.values.iter().zip(&scaled.values) {
                            for (a, b) in a.iter().zip(b) {
                                assert_eq!((f64::from(*a) * 1.25) as f32, *b);
                                position_samples += 1;
                            }
                        }
                    }
                }
                count += 1;
            }
        }
        assert_eq!(count, 36);
        assert!(position_samples > 0);
        eprintln!("actual weight Test clips {count}, fitted position component comparisons {position_samples}");
    }
}
