//! Shared manual-paint slot projection for live geometry and final bind.
//! The caller observes exact name identities (including inactive names); Rust
//! owns last-bone resolution, input order, filtering and normalization.
use crate::paint_influence::PaintInfluence;
const MAX_NAMES: usize = 65_536;
pub const MAX_PAINT_SLOT_ROWS: usize = 1_000_000;
pub const MAX_PAINT_SLOT_INFLUENCES: usize = 6_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintSlots {
    pub has_resolved: bool,
    pub joints: [u32; 4],
    pub weights: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintSlotError {
    Budget,
    Shape,
    InvalidIdentity,
    InvalidWeight,
}

/// Exact original last-name mapping, including duplicate actual bone names.
/// Every positive resolved input contributes to the denominator, even when
/// more than four supplied entries exist. Unknown or nonpositive entries are
/// skipped. Nonfinite numeric input and accumulator overflow refuse.
pub fn project_paint_slots(
    catalog: &[u32],
    name_count: usize,
    rows: &[Vec<PaintInfluence>],
) -> Result<Vec<PaintSlots>, PaintSlotError> {
    use PaintSlotError::*;
    if name_count > MAX_NAMES || catalog.len() > MAX_NAMES || rows.len() > MAX_PAINT_SLOT_ROWS {
        return Err(Budget);
    }
    let mut resolved = vec![None; name_count];
    for (i, &id) in catalog.iter().enumerate() {
        let slot = resolved.get_mut(id as usize).ok_or(InvalidIdentity)?;
        *slot = Some(i as u32);
    }
    let mut count = 0usize;
    let mut result = Vec::new();
    result.try_reserve_exact(rows.len()).map_err(|_| Budget)?;
    for row in rows {
        count = count.checked_add(row.len()).ok_or(Budget)?;
        if count > MAX_PAINT_SLOT_INFLUENCES {
            return Err(Budget);
        }
        let mut projection = PaintSlots {
            has_resolved: false,
            joints: [0; 4],
            weights: [0.; 4],
        };
        let mut total = 0.;
        let mut retained = 0usize;
        for influence in row {
            let bone = resolved.get(influence.id as usize).ok_or(InvalidIdentity)?;
            if !influence.weight.is_finite() {
                return Err(InvalidWeight);
            }
            if let Some(bone) = bone.filter(|_| influence.weight > 0.) {
                projection.has_resolved = true;
                total += influence.weight;
                if !total.is_finite() {
                    return Err(InvalidWeight);
                }
                if retained < 4 {
                    projection.joints[retained] = bone;
                    projection.weights[retained] = influence.weight;
                    retained += 1;
                }
            }
        }
        if projection.has_resolved {
            // total is strictly positive by admission; preserve byte-equivalent
            // zero padding (do not divide empty slots).
            for weight in &mut projection.weights[..retained] {
                *weight /= total;
            }
        }
        result.push(projection);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: u32, weight: f64) -> PaintInfluence {
        PaintInfluence { id, weight }
    }
    #[test]
    fn last_duplicate_identity_preserved_order_and_full_denominator() {
        let rows = vec![vec![
            row(2, 1.),
            row(0, 2.),
            row(1, 4.),
            row(2, 1.),
            row(0, 2.),
            row(3, 10.),
        ]];
        let out = project_paint_slots(&[0, 1, 0, 2], 4, &rows).unwrap();
        assert_eq!(
            out[0],
            PaintSlots {
                has_resolved: true,
                joints: [3, 2, 1, 3],
                weights: [0.1, 0.2, 0.4, 0.1]
            }
        );
    }
    #[test]
    fn unresolved_and_nonpositive_leave_caller_policy_explicit() {
        let rows = vec![vec![row(1, 1.), row(0, -0.5), row(0, -0.)], vec![]];
        let out = project_paint_slots(&[0], 2, &rows).unwrap();
        assert_eq!(
            out,
            vec![
                PaintSlots {
                    has_resolved: false,
                    joints: [0; 4],
                    weights: [0.; 4]
                };
                2
            ]
        );
    }
    #[test]
    fn late_invalid_or_overflow_returns_no_plan() {
        let rows = vec![vec![row(0, 1.)], vec![row(0, f64::NAN)]];
        assert_eq!(
            project_paint_slots(&[0], 1, &rows),
            Err(PaintSlotError::InvalidWeight)
        );
        let rows = vec![vec![row(0, f64::MAX), row(0, f64::MAX)]];
        assert_eq!(
            project_paint_slots(&[0], 1, &rows),
            Err(PaintSlotError::InvalidWeight)
        );
        let rows = vec![vec![row(1, 1.)]];
        assert_eq!(
            project_paint_slots(&[0], 1, &rows),
            Err(PaintSlotError::InvalidIdentity)
        );
    }
}
