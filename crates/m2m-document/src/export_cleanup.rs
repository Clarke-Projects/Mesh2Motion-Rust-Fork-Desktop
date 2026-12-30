//! Canonical detached export-cleanup keyframe selection (M2M-035-TS-EXPORT-CLEANUP).
//!
//! Mirrors the domain half of the legacy
//! `mesh2motion-app/src/lib/processes/export-to-file/ExportAnimationCleanupService.ts`:
//! glTF rejects animation inputs that are not strictly increasing
//! (ACCESSOR_ANIMATION_INPUT_NON_INCREASING), and KeyframeTrack stores times as
//! float32 while source times are parsed as float64, so distinct float64 times can
//! collapse into the same float32 value. The legacy service therefore drops every
//! keyframe whose time is not strictly greater than the last KEPT keyframe's time.
//!
//! Exact semantics frozen from the live legacy service + pinned Three 0.187
//! (coordination/reports/M2M-035-TS-EXPORT-CLEANUP/FROZEN_ORACLE_20261227.json):
//! - The first keyframe is ALWAYS kept (even NaN/Inf).
//! - Every later keyframe is kept iff `f32(time[i]) > f32(last_kept_time)`; NaN and
//!   +Inf comparisons are false, so a leading NaN swallows the whole track down to
//!   the first key, and a +Inf swallows every later key.
//! - Comparison happens on the float32-rounded values (the KeyframeTrack storage),
//!   not on the float64 sources.
//! - When every keyframe is kept the caller may reuse the input buffers untouched
//!   (the legacy service leaves the original Float32Array objects in place).
//! - Empty input is a no-op.
//!
//! Track-to-joint binding (which tracks target the exported skeleton) is Three
//! scene observation: `PropertyBinding.parseTrackName` + `PropertyBinding.findNode`
//! run on the TypeScript side and resolve to a per-track bound/unbound decision.
//! This crate deliberately does NOT mirror the track-name syntax there; callers
//! supply the resolved decision (see `filter_bound`).

/// Select the export-kept keyframe indices and their float32 times.
///
/// `values` is untouched; `kept` indexes map 1:1 into any value width
/// (`values.len() == times.len() * width`). Times are converted to float32 with
/// round-to-nearest-even before comparison, matching `Float32Array` storage.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportKeyframeSelection {
    /// Indices into the input arrays of the kept keyframes, in input order.
    pub kept: Vec<usize>,
    /// Float32 times of the kept keyframes (parallel to `kept`).
    pub times_f32: Vec<f32>,
    /// True when every input keyframe was kept; callers may then reuse the
    /// original buffers without reallocation (legacy identity behavior).
    pub all_kept: bool,
}

pub fn select_export_keyframes(times: &[f64]) -> ExportKeyframeSelection {
    let mut kept: Vec<usize> = Vec::with_capacity(times.len());
    let mut times_f32: Vec<f32> = Vec::with_capacity(times.len());
    for (index, &time) in times.iter().enumerate() {
        let rounded = time as f32;
        let is_strictly_new = match kept.last() {
            None => true,
            Some(_) => rounded > *times_f32.last().expect("kept/times length mismatch"),
        };
        if is_strictly_new {
            kept.push(index);
            times_f32.push(rounded);
        }
    }
    let all_kept = kept.len() == times.len();
    ExportKeyframeSelection {
        kept,
        times_f32,
        all_kept,
    }
}

/// Gather cleaned times/values for one track: float32 kept times plus the
/// values of the kept keyframes copied verbatim at the track's component width.
/// Returns `None` only when the input is internally inconsistent
/// (`values.len() % times.len() != 0`); empty input yields empty output.
pub fn clean_track(times: &[f64], values: &[f64]) -> Option<(Vec<f32>, Vec<f64>)> {
    if times.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }
    if !values.len().is_multiple_of(times.len()) {
        return None;
    }
    let width = values.len() / times.len();
    let selection = select_export_keyframes(times);
    let mut cleaned_values = Vec::with_capacity(selection.kept.len() * width);
    for &index in &selection.kept {
        let start = index * width;
        cleaned_values.extend_from_slice(&values[start..start + width]);
    }
    Some((selection.times_f32, cleaned_values))
}

/// Resolve a track list against observed binding decisions.
///
/// `bound` carries one legacy-observation result per track (the TypeScript side
/// computed `PropertyBinding.findNode(export_root, nodeName) !== null` for any
/// export root). Returns the kept track indices in input order. Tracks whose
/// name the legacy parser cannot parse throw on the TypeScript side BEFORE this
/// point, so they never reach the Rust domain (frozen oracle: malformed names
/// abort the whole legacy cleanup); callers that pre-filter typed-malformed
/// tracks keep that refusal explicit.
pub fn filter_bound(bound: impl IntoIterator<Item = bool>) -> Vec<usize> {
    bound
        .into_iter()
        .enumerate()
        .filter_map(|(index, is_bound)| if is_bound { Some(index) } else { None })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Frozen from FROZEN_ORACLE_20261227.json (live legacy service, Three 0.187).
    // Each case lists input times (as parsed float64) and the exact kept f32 times.

    #[test]
    fn strictly_increasing_is_untouched_and_flagged() {
        let times = [0.0_f64, 0.5, 1.0];
        let selection = select_export_keyframes(&times);
        assert!(selection.all_kept);
        assert_eq!(selection.kept, [0, 1, 2]);
        assert_eq!(selection.times_f32, [0.0_f32, 0.5, 1.0]);
    }

    #[test]
    fn float32_collapse_drops_the_middle_key() {
        // 4/3 and the next float64 both round to the same float32 (legacy test case).
        let a = 4.0_f64 / 3.0;
        let b = a + f64::EPSILON;
        assert_eq!(a as f32, b as f32);
        let selection = select_export_keyframes(&[0.0, a, b, 2.0]);
        assert!(!selection.all_kept);
        assert_eq!(selection.kept, [0, 1, 3]);
        assert_eq!(selection.times_f32, [0.0, a as f32, 2.0]);
    }

    #[test]
    fn duplicates_and_decreasing_collapse_to_first_of_run() {
        let selection = select_export_keyframes(&[1.0, 1.0, 2.0]);
        assert_eq!(selection.kept, [0, 2]);
        let selection = select_export_keyframes(&[2.0, 1.0, 0.0]);
        assert_eq!(selection.kept, [0]);
        let selection = select_export_keyframes(&[0.0, 0.0, 0.0]);
        assert_eq!(selection.kept, [0]);
    }

    #[test]
    fn leading_nan_swallows_the_whole_track() {
        // Frozen legacy behavior: the first key is always kept; NaN comparisons are
        // false, so every later key is dropped and the track collapses to one key.
        let nan = f64::NAN;
        let selection = select_export_keyframes(&[nan, 0.5, 1.0]);
        assert_eq!(selection.kept, [0]);
        assert!(selection.times_f32[0].is_nan());
    }

    #[test]
    fn middle_nan_and_infinity_drop_only_unorderable_keys() {
        let nan = f64::NAN;
        let selection = select_export_keyframes(&[0.0, nan, 1.0]);
        assert_eq!(selection.kept, [0, 2]);
        let selection = select_export_keyframes(&[0.0, f64::INFINITY, 1.0]);
        assert_eq!(selection.kept, [0, 1]);
    }

    #[test]
    fn negative_single_and_tiny_gaps() {
        let selection = select_export_keyframes(&[-1.0, 0.0, 1.0]);
        assert!(selection.all_kept);
        let selection = select_export_keyframes(&[0.5]);
        assert!(selection.all_kept);
        // 1e-8 and 2e-8 are distinct float32 values: all kept (frozen oracle).
        let selection = select_export_keyframes(&[0.0, 1e-8, 2e-8]);
        assert!(selection.all_kept);
    }

    #[test]
    fn large_magnitude_float32_collapse() {
        // 1e8+1 collapses onto 1e8 in float32 (frozen oracle keeps [0, 1e8]).
        let selection = select_export_keyframes(&[0.0, 1e8, 1e8 + 1.0]);
        assert_eq!(selection.kept, [0, 1]);
    }

    #[test]
    fn empty_input_is_a_noop() {
        let selection = select_export_keyframes(&[]);
        assert!(selection.all_kept);
        assert!(selection.kept.is_empty());
        assert!(clean_track(&[], &[]).unwrap().0.is_empty());
    }

    #[test]
    fn clean_track_gathers_values_at_kept_indices() {
        // Quaternion-width track with a duplicate time (frozen quaternion-dup case).
        let times = [0.0_f64, 1.0, 1.0, 2.0];
        let values = [
            0.0, 0.0, 0.0, 1.0, //
            0.0, 0.0, 0.0, 1.0, //
            9.0, 9.0, 9.0, 9.0, // duplicate-time key, must drop
            1.0, 0.0, 0.0, 0.0,
        ];
        let (clean_times, clean_values) = clean_track(&times, &values).unwrap();
        assert_eq!(clean_times, [0.0, 1.0, 2.0]);
        assert_eq!(
            clean_values,
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn inconsistent_width_is_refused() {
        assert!(clean_track(&[0.0, 1.0], &[0.0, 1.0, 2.0]).is_none());
    }

    #[test]
    fn filter_bound_keeps_input_order() {
        assert_eq!(filter_bound([true, false, true, true]), [0, 2, 3]);
        assert_eq!(filter_bound(Vec::<bool>::new()), Vec::<usize>::new());
    }
}
