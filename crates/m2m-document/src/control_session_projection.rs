//! Read-only frontend inspection projection. Native MCP server filtering/limits
//! are deliberately separate (manifest behavior differs for mixed snapshots).
//! The browser retains the actual snapshot, validation, lifecycle, permission
//! and error envelopes; the shared Rust domain owns selection/truncation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidObservation;

/// Each row is an observed bitmask: loaded, manifest, custom, rig match.
/// Presence of any loaded row suppresses the manifest even if that loaded row
/// is later removed by the custom or rig filter, exactly as the original.
pub fn select_animations(
    rows: &[u8],
    include_custom: bool,
    include_manifest: bool,
) -> Result<Vec<usize>, InvalidObservation> {
    if rows.iter().any(|r| *r > 15 || r & 3 == 3) {
        return Err(InvalidObservation);
    }
    let has_loaded = rows.iter().any(|r| r & 1 != 0);
    Ok(rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let eligible_origin = if has_loaded {
                r & 1 != 0
            } else {
                include_manifest && r & 2 != 0
            };
            (eligible_origin && (include_custom || r & 4 == 0) && r & 8 != 0).then_some(i)
        })
        .collect())
}

/// Only decisions, not copied scene counts: preserve the exact observed
/// original JS numeric values when unclamped, including signed zero. The
/// caller has already checked maxBones's historical positive-integer rule.
pub fn scene_count_plan(bones: f64, max_bones: Option<f64>, retain_counts: bool) -> u32 {
    u32::from(max_bones.is_some_and(|max| bones > max)) | (u32::from(!retain_counts) << 1)
}
