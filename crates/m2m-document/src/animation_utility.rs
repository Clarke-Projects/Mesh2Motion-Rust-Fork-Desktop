//! Pure animation-clip track math — M2M-035 ledger row 84
//! (`lib/processes/animations-listing/AnimationUtility.ts`).
//!
//! Frozen oracle: `coordination/reports/M2M-035-BATCH1/FROZEN_ORACLE_BATCH1_20261227.json`
//! (`animation_utility` section) — captured from the ACTUAL TS class against real Three
//! `AnimationClip`/`KeyframeTrack` objects; every expected value below is the f64 widening
//! of the TS `Float32Array` output, so bit-identical results are asserted.
//!
//! Representation: Three track values/times are `Float32Array` → Rust `Vec<f32>`; JS number
//! arithmetic happens in f64, so every multiply is `(value as f64 * factor) as f32`
//! (exact Three semantics, oracle-verified). Sign flips are exact in both directions.
//!
//! Frozen QUIRKS (preserved deliberately — oracle-backed):
//! - `clean_track_data` lowercases the TRACK name but NOT the bone name: a capitalized
//!   bone (`'Hips'`) matches nothing; only lowercase bones (`'hips'`) match. `undefined`
//!   becomes the literal string `"undefined.position"`.
//! - `clean_track_data` rotation match `name.contains("quaternion")` is CASE-SENSITIVE:
//!   a `'Bone.Quaternion'` track is removed unless it matches the position rule.
//! - Mirroring's pair regex `/_l\.quaternion$/` is case-sensitive, so uppercase
//!   `'_L.quaternion'` tracks (e.g. `'LeftArm_L.quaternion'`) are SILENTLY NEVER SWAPPED
//!   (the replaced right-name keeps its case and the exact-match lookup then misses).
//! - `apply_arm_extension_warp` treats `percentage / 100` as RADIANS (Three
//!   `setFromAxisAngle`), and the `_l` match is labelled "right" in the TS source
//!   (`upperarm_l` → axis `(0,0,-1)`); both preserved.
//! - Partial final chunks: the TS loops write past the end of `Float32Array`, which is a
//!   silent no-op — Rust transforms present components and ignores missing writes.
//! - The TS pair type carries `original_animation_clip` + `metadata`, but NO static method
//!   ever reads them (oracle-verified) — the Rust API takes display clips only.

/// A Three `KeyframeTrack` reduced to its observable parts (name + typed-array payloads).
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframeTrack {
    pub name: String,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}

/// A Three `AnimationClip` reduced to its observable parts.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f64,
    pub tracks: Vec<KeyframeTrack>,
}

impl AnimationClip {
    /// TS `deep_clone_animation_clip`: structural clone (tracks cloned, values copied).
    pub fn deep_clone(&self) -> Self {
        self.clone()
    }
}

/// Browser string observations, preserving UTF-16 code units including unpaired
/// surrogates. The host supplies its actual JS toLowerCase result; Rust owns all
/// matching/index/order decisions. This avoids locale/Unicode casing drift.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedTrackName {
    #[serde(deserialize_with = "deserialize_name_units")]
    pub original: Vec<u16>,
    #[serde(deserialize_with = "deserialize_name_units")]
    pub lower: Vec<u16>,
}

fn deserialize_name_units<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<u16>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Text(String),
        Units(Vec<u16>),
    }
    match <Wire as serde::Deserialize>::deserialize(deserializer)? {
        Wire::Text(value) => Ok(value.encode_utf16().collect()),
        Wire::Units(value) => Ok(value),
    }
}

impl ObservedTrackName {
    fn from_str(value: &str) -> Self {
        Self {
            original: value.encode_utf16().collect(),
            lower: value.to_lowercase().encode_utf16().collect(),
        }
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrackOperation {
    Clean {
        root_motion: bool,
        bone_original: Option<Vec<u16>>,
    },
    Scale,
    Basic,
    BoneScale {
        bone_lower: Option<Vec<u16>>,
        scale: f64,
    },
    Arm,
    Mirror,
}

#[derive(Default, Debug, PartialEq, serde::Serialize)]
pub struct TrackPlan {
    pub indices: Vec<usize>,
    /// (track index, axis sign): -Z for left name, +Z for right name.
    pub arms: Vec<(usize, i8)>,
    pub swaps: Vec<(usize, usize)>,
    pub center: Vec<usize>,
    pub hips: Vec<usize>,
}

fn ascii(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}
pub fn is_root_motion(lower: &[u16]) -> bool {
    lower.ends_with(&[b'r' as u16, b'm' as u16])
}

fn contains_units(haystack: &[u16], needle: &[u16]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|part| part == needle)
}

/// Sole metadata classification/ordering owner; leaves Three object identity
/// and raw f32 storage in the host adapter.
pub fn plan_tracks(names: &[ObservedTrackName], operation: &TrackOperation) -> TrackPlan {
    let mut result = TrackPlan::default();
    let quaternion = ascii("quaternion");
    let position = ascii("position");
    let dot_position = ascii(".position");
    match operation {
        TrackOperation::Basic => {
            result = plan_tracks(names, &TrackOperation::Mirror);
            result.indices = plan_tracks(names, &TrackOperation::Scale).indices;
            result.arms = plan_tracks(names, &TrackOperation::Arm).arms;
        }
        TrackOperation::Clean {
            root_motion,
            bone_original,
        } => {
            let mut name = bone_original.clone().unwrap_or_else(|| ascii("undefined"));
            name.extend_from_slice(&dot_position);
            let root = ascii("root.position");
            for (i, track) in names.iter().enumerate() {
                if contains_units(&track.original, &quaternion)
                    || contains_units(&track.lower, &name)
                    || (*root_motion && contains_units(&track.lower, &root))
                {
                    result.indices.push(i);
                }
            }
        }
        TrackOperation::Scale => {
            for (i, track) in names.iter().enumerate() {
                if contains_units(&track.original, &dot_position) {
                    result.indices.push(i);
                }
            }
        }
        TrackOperation::BoneScale { bone_lower, scale } => {
            if *scale == 1.0 {
                return result;
            }
            if let Some(bone) = bone_lower {
                let mut name = bone.clone();
                name.extend_from_slice(&dot_position);
                for (i, track) in names.iter().enumerate() {
                    if contains_units(&track.lower, &name) {
                        result.indices.push(i);
                    }
                }
            }
        }
        TrackOperation::Arm => {
            let left = ascii("upperarm_l");
            let right = ascii("upperarm_r");
            for (i, track) in names.iter().enumerate() {
                if !contains_units(&track.original, &quaternion) {
                    continue;
                }
                if contains_units(&track.original, &right) {
                    result.arms.push((i, 1));
                } else if contains_units(&track.original, &left) {
                    result.arms.push((i, -1));
                }
            }
        }
        TrackOperation::Mirror => {
            let left = ascii("_l.quaternion");
            let right = ascii("_r.quaternion");
            let center: Vec<_> = ["spine", "hips", "pelvis", "neck", "head", "torso", "chest"]
                .iter()
                .map(|name| ascii(name))
                .collect();
            let hips = ascii("hips");
            let pelvis = ascii("pelvis");
            // First occurrence preserves the original findIndex semantics
            // while avoiding repeated O(n²) name scans for large imported rigs.
            let mut first_lower = std::collections::BTreeMap::new();
            for (i, track) in names.iter().enumerate() {
                first_lower.entry(track.lower.as_slice()).or_insert(i);
            }
            for (i, track) in names.iter().enumerate() {
                if track.lower.ends_with(&left) {
                    let mut right_name = track.original.clone();
                    if track.original.ends_with(&left) {
                        right_name.truncate(right_name.len() - left.len());
                        right_name.extend_from_slice(&right);
                    }
                    if let Some(&j) = first_lower.get(right_name.as_slice()) {
                        result.swaps.push((i, j));
                    }
                }
                if contains_units(&track.original, &quaternion)
                    && center.iter().any(|bone| contains_units(&track.lower, bone))
                {
                    result.center.push(i);
                }
                if contains_units(&track.original, &position)
                    && (contains_units(&track.lower, &hips)
                        || contains_units(&track.lower, &pelvis))
                {
                    result.hips.push(i);
                }
            }
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueOperation {
    Scale,
    ArmLeft,
    ArmRight,
    PairMirror,
    CenterMirror,
    HipsMirror,
}
impl ValueOperation {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Scale),
            1 => Some(Self::ArmLeft),
            2 => Some(Self::ArmRight),
            3 => Some(Self::PairMirror),
            4 => Some(Self::CenterMirror),
            5 => Some(Self::HipsMirror),
            _ => None,
        }
    }
}

/// Three numeric behavior, including the present elements of partial trailing
/// groups. JS writes past typed array extent are ignored, not whole-group skips.
/// Arm partial quaternion defaults match Three's constructor (0,0,0,1).
pub fn transform_track_values(values: &mut [f32], op: ValueOperation, arg: f64, keyframes: usize) {
    match op {
        ValueOperation::Scale => {
            for value in values {
                *value = (*value as f64 * arg) as f32;
            }
        }
        ValueOperation::ArmLeft | ValueOperation::ArmRight => {
            let sign = if op == ValueOperation::ArmLeft {
                -1.0
            } else {
                1.0
            };
            let angle = arg / 100.0;
            let sin = (angle / 2.0).sin();
            let warp = [0.0 * sin, 0.0 * sin, sign * sin, (angle / 2.0).cos()];
            let [bx, by, bz, bw] = warp;
            for chunk in values.chunks_mut(4).take(keyframes) {
                let mut a = [0.0, 0.0, 0.0, 1.0];
                for (target, value) in a.iter_mut().zip(chunk.iter()) {
                    *target = *value as f64;
                }
                let [ax, ay, az, aw] = a;
                let product = [
                    ax * bw + aw * bx + ay * bz - az * by,
                    ay * bw + aw * by + az * bx - ax * bz,
                    az * bw + aw * bz + ax * by - ay * bx,
                    aw * bw - ax * bx - ay * by - az * bz,
                ];
                for (target, value) in chunk.iter_mut().zip(product) {
                    *target = value as f32;
                }
            }
        }
        ValueOperation::PairMirror => {
            for chunk in values.chunks_mut(4) {
                chunk[0] = -chunk[0];
                if let Some(w) = chunk.get_mut(3) {
                    *w = -*w;
                }
            }
        }
        ValueOperation::CenterMirror => {
            for chunk in values.chunks_mut(4) {
                for index in [1, 2] {
                    if let Some(value) = chunk.get_mut(index) {
                        *value = -*value;
                    }
                }
            }
        }
        ValueOperation::HipsMirror => {
            for chunk in values.chunks_mut(3) {
                chunk[0] = -chunk[0];
            }
        }
    }
}

pub fn mirrored_name(name: &[u16]) -> Vec<u16> {
    let mut output = name.to_vec();
    output.extend_from_slice(&ascii("_mirror"));
    output
}

fn observed_names(clip: &AnimationClip) -> Vec<ObservedTrackName> {
    clip.tracks
        .iter()
        .map(|track| ObservedTrackName::from_str(&track.name))
        .collect()
}

pub fn apply_skeleton_scale_to_position_keyframes(clips: &mut [AnimationClip], scale: f64) {
    for clip in clips {
        let plan = plan_tracks(&observed_names(clip), &TrackOperation::Scale);
        for i in plan.indices {
            transform_track_values(&mut clip.tracks[i].values, ValueOperation::Scale, scale, 0);
        }
    }
}
pub fn apply_position_tracking_bone_scale(
    clips: &mut [AnimationClip],
    bone: Option<&str>,
    scale: f64,
) {
    for clip in clips {
        let plan = plan_tracks(
            &observed_names(clip),
            &TrackOperation::BoneScale {
                bone_lower: bone.map(|value| value.to_lowercase().encode_utf16().collect()),
                scale,
            },
        );
        for i in plan.indices {
            transform_track_values(&mut clip.tracks[i].values, ValueOperation::Scale, scale, 0);
        }
    }
}
pub fn deep_clone_animation_clips(clips: &[AnimationClip]) -> Vec<AnimationClip> {
    clips.iter().map(AnimationClip::deep_clone).collect()
}
pub fn clean_track_data(clips: &mut [AnimationClip], bone: Option<&str>) {
    for clip in clips {
        let plan = plan_tracks(
            &observed_names(clip),
            &TrackOperation::Clean {
                root_motion: is_root_motion(
                    &clip.name.to_lowercase().encode_utf16().collect::<Vec<_>>(),
                ),
                bone_original: bone.map(|value| value.encode_utf16().collect()),
            },
        );
        let mut keep = plan.indices.into_iter().peekable();
        let mut index = 0;
        clip.tracks.retain(|_| {
            let yes = keep.peek() == Some(&index);
            if yes {
                keep.next();
            }
            index += 1;
            yes
        });
    }
}
pub fn apply_arm_extension_warp(clips: &mut [AnimationClip], percentage: f64) {
    for clip in clips {
        let plan = plan_tracks(&observed_names(clip), &TrackOperation::Arm);
        for (i, sign) in plan.arms {
            let track = &mut clip.tracks[i];
            let op = if sign < 0 {
                ValueOperation::ArmLeft
            } else {
                ValueOperation::ArmRight
            };
            transform_track_values(&mut track.values, op, percentage, track.times.len());
        }
    }
}
pub fn apply_animation_mirroring(clips: &mut [AnimationClip]) {
    for clip in clips {
        let plan = plan_tracks(&observed_names(clip), &TrackOperation::Mirror);
        for (l, r) in plan.swaps {
            let mut left = clip.tracks[l].values.clone();
            let mut right = clip.tracks[r].values.clone();
            let left_times = clip.tracks[l].times.clone();
            let right_times = clip.tracks[r].times.clone();
            transform_track_values(&mut left, ValueOperation::PairMirror, 0.0, 0);
            transform_track_values(&mut right, ValueOperation::PairMirror, 0.0, 0);
            clip.tracks[l].values = right;
            clip.tracks[l].times = right_times;
            clip.tracks[r].values = left;
            clip.tracks[r].times = left_times;
        }
        for i in plan.center {
            transform_track_values(
                &mut clip.tracks[i].values,
                ValueOperation::CenterMirror,
                0.0,
                0,
            );
        }
        for i in plan.hips {
            transform_track_values(
                &mut clip.tracks[i].values,
                ValueOperation::HipsMirror,
                0.0,
                0,
            );
        }
    }
}
pub fn create_mirrored_clip(source: &AnimationClip) -> AnimationClip {
    let mut mirrored = source.deep_clone();
    // Rust strings are already valid UTF-8; the live bridge preserves arbitrary
    // UTF-16 name units directly using mirrored_name.
    mirrored.name = String::from_utf16_lossy(&mirrored_name(
        &mirrored.name.encode_utf16().collect::<Vec<_>>(),
    ));
    apply_animation_mirroring(std::slice::from_mut(&mut mirrored));
    mirrored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn present_partial_components_and_exact_utf16_planning() {
        let mut values = [1.0, 2.0, 3.0, -0.0, 5.0];
        transform_track_values(&mut values, ValueOperation::Scale, 2.0, 0);
        assert_eq!(values, [2.0, 4.0, 6.0, -0.0, 10.0]);
        transform_track_values(&mut values, ValueOperation::PairMirror, 0.0, 0);
        assert_eq!(values[3].to_bits(), 0.0_f32.to_bits());
        assert_eq!(values[4], -10.0);
        let mut arm = [0.25, 0.5];
        transform_track_values(&mut arm, ValueOperation::ArmLeft, 0.0, 1);
        assert_eq!(arm, [0.25, 0.5]);
        let name = ObservedTrackName {
            original: vec![
                0xd800, 95, 108, 46, 113, 117, 97, 116, 101, 114, 110, 105, 111, 110,
            ],
            lower: vec![
                0xd800, 95, 108, 46, 113, 117, 97, 116, 101, 114, 110, 105, 111, 110,
            ],
        };
        let mut right = name.clone();
        right.original[2] = 114;
        right.lower[2] = 114;
        let result = plan_tracks(&[name, right.clone(), right], &TrackOperation::Mirror);
        assert_eq!(result.swaps, vec![(0, 1)]);
        assert_eq!(&mirrored_name(&[0xd800])[..1], &[0xd800]);
    }

    fn f32s(values: &[f64]) -> Vec<f32> {
        values.iter().map(|v| *v as f32).collect()
    }

    /// The frozen fixture clip (exact tracks from the capture).
    fn fixture_clip(name: &str) -> AnimationClip {
        AnimationClip {
            name: name.to_string(),
            duration: 2.5,
            tracks: vec![
                KeyframeTrack {
                    name: "Hips.position".into(),
                    times: f32s(&[0.0, 0.5, 1.0]),
                    values: f32s(&[0.1, 1.0, 0.2, 0.3, 1.1, 0.4]),
                },
                KeyframeTrack {
                    name: "Hips.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[0.0, 0.0, 0.0, 1.0, 0.1, 0.0, 0.0, 0.9949874]),
                },
                KeyframeTrack {
                    name: "LeftArm_L.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[0.3, -0.1, 0.2, 0.9, 0.2, 0.1, 0.3, 0.9]),
                },
                KeyframeTrack {
                    name: "LeftArm_R.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[-0.4, 0.2, -0.3, 0.8, 0.4, 0.2, -0.1, 0.9]),
                },
                KeyframeTrack {
                    name: "upperarm_l.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[0.1, 0.2, 0.3, 0.9, 0.0, 0.0, 0.0, 1.0]),
                },
                KeyframeTrack {
                    name: "upperarm_r.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[-0.2, 0.1, 0.4, 0.8, 0.1, 0.0, 0.0, 0.995]),
                },
                KeyframeTrack {
                    name: "Spine.quaternion".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[0.1, 0.2, 0.3, 0.9, 0.0, 0.0, 0.0, 1.0]),
                },
                KeyframeTrack {
                    name: "root.position".into(),
                    times: f32s(&[0.0, 1.0]),
                    values: f32s(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
                },
            ],
        }
    }

    fn values_of(clip: &AnimationClip, track_name: &str) -> Vec<f32> {
        clip.tracks
            .iter()
            .find(|t| t.name == track_name)
            .expect("track present")
            .values
            .clone()
    }

    /// Oracle: Hips.position × 1.5 (f32 widenings), quaternions/root untouched by name.
    #[test]
    fn scale_skeleton_matches_oracle() {
        let mut clip = fixture_clip("Walk");
        apply_skeleton_scale_to_position_keyframes(std::slice::from_mut(&mut clip), 1.5);
        assert_eq!(
            values_of(&clip, "Hips.position"),
            f32s(&[
                0.15000000596046448,
                1.5,
                0.30000001192092896,
                0.45000001788139343,
                1.6500000953674316,
                0.6000000238418579
            ])
        );
        // root.position also scaled (contains '.position') — full oracle array.
        assert_eq!(
            values_of(&clip, "root.position"),
            f32s(&[1.5, 3.0, 4.5, 6.0, 7.5, 9.0])
        );
        // Quaternion untouched.
        assert_eq!(values_of(&clip, "Hips.quaternion")[0], 0.0);
    }

    /// Oracle: bone scale × 2.0 elementwise; undefined bone and scale 1.0 are no-ops;
    /// the bone name IS lowercased (uppercase 'HIPS' matches).
    #[test]
    fn position_tracking_scale_matches_oracle() {
        let mut clip = fixture_clip("Walk");
        apply_position_tracking_bone_scale(std::slice::from_mut(&mut clip), Some("Hips"), 2.0);
        assert_eq!(
            values_of(&clip, "Hips.position"),
            f32s(&[
                0.20000000298023224,
                2.0,
                0.4000000059604645,
                0.6000000238418579,
                2.200000047683716,
                0.800000011920929
            ])
        );
        // Elementwise × 2 of the fixture (step-by-1, not by 3).
        let mut clip2 = fixture_clip("Walk");
        apply_position_tracking_bone_scale(std::slice::from_mut(&mut clip2), Some("HIPS"), 3.0);
        assert_eq!(
            values_of(&clip2, "Hips.position")[0],
            (0.1f32 as f64 * 3.0) as f32
        );
        let mut clip3 = fixture_clip("Walk");
        apply_position_tracking_bone_scale(std::slice::from_mut(&mut clip3), None, 2.0);
        assert_eq!(
            values_of(&clip3, "Hips.position"),
            f32s(&[0.1, 1.0, 0.2, 0.3, 1.1, 0.4])
        );
        let mut clip4 = fixture_clip("Walk");
        apply_position_tracking_bone_scale(std::slice::from_mut(&mut clip4), Some("Hips"), 1.0);
        assert_eq!(
            values_of(&clip4, "Hips.position"),
            f32s(&[0.1, 1.0, 0.2, 0.3, 1.1, 0.4])
        );
    }

    /// Oracle: clone independence + name/duration/track-count preservation.
    #[test]
    fn deep_clone_is_independent() {
        let original = fixture_clip("Walk");
        let mut clone = original.deep_clone();
        clone.tracks[0].values[0] = 99.0;
        assert_eq!(original.tracks[0].values[0], 0.1f32);
        assert_eq!(clone.name, "Walk");
        assert_eq!(clone.duration, 2.5);
        assert_eq!(clone.tracks.len(), 8);
        assert_eq!(
            deep_clone_animation_clips(std::slice::from_ref(&original))[0],
            original
        );
    }

    /// Oracle: clean_track_data — RM clips keep root.position; quaternion tracks kept
    /// (case-sensitive); the capitalized-bone quirk removes Hips.position for 'Hips';
    /// undefined bone keeps only the lowercase-'quaternion' track.
    #[test]
    fn clean_track_data_matches_oracle_quirks() {
        let mut rm = fixture_clip("Run_RM");
        clean_track_data(std::slice::from_mut(&mut rm), Some("Hips"));
        let rm_names: Vec<&str> = rm.tracks.iter().map(|t| t.name.as_str()).collect();
        assert!(
            rm_names.contains(&"root.position"),
            "RM clip keeps root.position"
        );
        assert!(rm_names.contains(&"Hips.quaternion"));
        assert!(
            !rm_names.contains(&"Hips.position"),
            "capitalized bone matches nothing (oracle clean_rm_clip)"
        );
        assert_eq!(rm_names.len(), 7);
        // Capitalized bone 'Hips' matches NOTHING position-related (frozen quirk):
        let mut walk = fixture_clip("Walk");
        clean_track_data(std::slice::from_mut(&mut walk), Some("Hips"));
        let walk_names: Vec<&str> = walk.tracks.iter().map(|t| t.name.as_str()).collect();
        assert!(!walk_names.contains(&"root.position"));
        assert!(!walk_names.contains(&"Hips.position"));
        assert!(walk_names.contains(&"Hips.quaternion"));
        // Capital-Q quaternion track removed; 'hips' lowercase bone keeps Hips.position.
        let mut odd = fixture_clip("Odd");
        odd.tracks.push(KeyframeTrack {
            name: "Bone.Quaternion".into(),
            times: f32s(&[0.0]),
            values: f32s(&[0.0, 0.0, 0.0, 1.0]),
        });
        clean_track_data(std::slice::from_mut(&mut odd), Some("hips"));
        let odd_names: Vec<&str> = odd.tracks.iter().map(|t| t.name.as_str()).collect();
        assert!(
            !odd_names.contains(&"Bone.Quaternion"),
            "capital-Q quaternion must be removed"
        );
        assert!(
            odd_names.contains(&"Hips.position"),
            "lowercase bone must keep position"
        );
        // Undefined bone → "undefined.position" matches nothing but 'quaternion'.
        let mut none_bone = AnimationClip {
            name: "Walk".into(),
            duration: 1.0,
            tracks: vec![
                KeyframeTrack {
                    name: "Hips.position".into(),
                    times: f32s(&[0.0]),
                    values: f32s(&[1.0, 2.0, 3.0]),
                },
                KeyframeTrack {
                    name: "Hips.quaternion".into(),
                    times: f32s(&[0.0]),
                    values: f32s(&[0.0, 0.0, 0.0, 1.0]),
                },
                KeyframeTrack {
                    name: "root.position".into(),
                    times: f32s(&[0.0]),
                    values: f32s(&[1.0, 2.0, 3.0]),
                },
            ],
        };
        clean_track_data(std::slice::from_mut(&mut none_bone), None);
        let none_names: Vec<&str> = none_bone.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(none_names, vec!["Hips.quaternion"]);
    }

    /// Oracle: arm warp — existing × axisAngle((0,0,∓1), pct/100 rad), bit-exact.
    #[test]
    fn arm_extension_warp_matches_oracle_bit_exact() {
        let mut clip = fixture_clip("Walk");
        apply_arm_extension_warp(std::slice::from_mut(&mut clip), 25.0);
        assert_eq!(
            values_of(&clip, "upperarm_l.quaternion"),
            f32s(&[
                0.07428482174873352,
                0.2109070122241974,
                0.18545205891132355,
                0.9303802847862244,
                0.0,
                0.0,
                -0.1246747300028801,
                0.9921976923942566
            ])
        );
        assert_eq!(
            values_of(&clip, "upperarm_r.quaternion"),
            f32s(&[
                -0.18597206473350525,
                0.1241547167301178,
                0.4966188669204712,
                0.743888258934021,
                0.09921976923942566,
                -0.01246747374534607,
                0.12405136227607727,
                0.9872366786003113
            ])
        );
        // Non-upperarm quaternion tracks untouched.
        assert_eq!(
            values_of(&clip, "LeftArm_L.quaternion"),
            f32s(&[0.3, -0.1, 0.2, 0.9, 0.2, 0.1, 0.3, 0.9])
        );
        // Percentage 0 → identity warp → values unchanged.
        let mut zero = fixture_clip("Walk");
        apply_arm_extension_warp(std::slice::from_mut(&mut zero), 0.0);
        assert_eq!(
            values_of(&zero, "upperarm_l.quaternion"),
            f32s(&[0.1, 0.2, 0.3, 0.9, 0.0, 0.0, 0.0, 1.0])
        );
    }

    /// Oracle: mirroring — lowercase `_l/_r` pairs swap with X/W mirror; UPPERCASE
    /// `_L/_R` pairs are silently skipped; center bones flip Y/Z; hips position flips X.
    #[test]
    fn animation_mirroring_matches_oracle() {
        let mut clip = fixture_clip("Walk");
        apply_animation_mirroring(std::slice::from_mut(&mut clip));
        // upperarm pair swapped + mirrored (x,w flip).
        assert_eq!(
            values_of(&clip, "upperarm_l.quaternion"),
            f32s(&[0.2, 0.1, 0.4, -0.8, -0.1, 0.0, 0.0, -0.995])
        );
        // right ← mirror(original upperarm_l [0.1,0.2,0.3,0.9 | 0,0,0,1]) = x/w flip.
        assert_eq!(
            values_of(&clip, "upperarm_r.quaternion"),
            f32s(&[-0.1, 0.2, 0.3, -0.9, 0.0, 0.0, 0.0, -1.0])
        );
        // Uppercase _L/_R untouched (frozen case-sensitive-regex quirk).
        assert_eq!(
            values_of(&clip, "LeftArm_L.quaternion"),
            f32s(&[0.3, -0.1, 0.2, 0.9, 0.2, 0.1, 0.3, 0.9])
        );
        assert_eq!(
            values_of(&clip, "LeftArm_R.quaternion"),
            f32s(&[-0.4, 0.2, -0.3, 0.8, 0.4, 0.2, -0.1, 0.9])
        );
        // Center bone: Spine y/z flipped (x,w kept).
        assert_eq!(
            values_of(&clip, "Spine.quaternion"),
            f32s(&[0.1, -0.2, -0.3, 0.8999999761581421, 0.0, 0.0, 0.0, 1.0])
        );
        // Hips position: X flipped in EVERY keyframe (oracle: 0.3 -> -0.3 too).
        assert_eq!(
            values_of(&clip, "Hips.position"),
            f32s(&[
                -0.10000000149011612,
                1.0,
                0.20000000298023224,
                -0.30000001192092896,
                1.100000023841858,
                0.4000000059604645
            ])
        );
        // root.position untouched (no hips/pelvis in name).
        assert_eq!(
            values_of(&clip, "root.position"),
            f32s(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0])
        );
        // Times swapped with values (left got right times).
        assert_eq!(values_of(&clip, "upperarm_l.quaternion").len(), 8);
    }

    /// Oracle: create_mirrored_clip renames with _mirror and leaves the source intact.
    #[test]
    fn create_mirrored_clip_matches_oracle() {
        let source = fixture_clip("Walk");
        let mirrored = create_mirrored_clip(&source);
        assert_eq!(mirrored.name, "Walk_mirror");
        assert_eq!(source.name, "Walk");
        assert_eq!(
            values_of(&mirrored, "upperarm_l.quaternion"),
            f32s(&[0.2, 0.1, 0.4, -0.8, -0.1, 0.0, 0.0, -0.995])
        );
    }
}
