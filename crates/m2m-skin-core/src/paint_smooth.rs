//! Detached brush smoothing over a single observed, ordered influence snapshot.
//! Unlike automatic seam smoothing, this uses actual paint adjacency and the
//! original per-dab map insertion order. No scene or history mutation.
use crate::paint_influence::{
    brush_amount, validate_paint_catalog, validate_paint_row, PaintInfluence, PaintInfluenceError,
};
use std::collections::HashMap;

const EPS: f64 = 1e-6;
pub const MAX_PAINT_SNAPSHOT_ROWS: usize = 1_000_000;
pub const MAX_PAINT_NEIGHBOR_VISITS: usize = 6_000_000;

#[derive(Debug, Clone, Copy)]
pub struct PaintSmoothTarget {
    pub row: usize,
    pub falloff: f64,
    pub start: usize,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintSmoothError {
    Influence(PaintInfluenceError),
    Shape,
    Budget,
    DuplicateTarget,
}

impl From<PaintInfluenceError> for PaintSmoothError {
    fn from(error: PaintInfluenceError) -> Self {
        Self::Influence(error)
    }
}

/// Lookup table preserves insertion order separately from hash lookup; iteration
/// is always over the ordered vector and never over the hash map.
#[derive(Default)]
struct OrderedWeights {
    rows: Vec<PaintInfluence>,
    index: HashMap<u32, usize>,
}
impl OrderedWeights {
    fn clear(&mut self) {
        self.rows.clear();
        self.index.clear();
    }
    fn add(&mut self, id: u32, weight: f64) {
        if let Some(&i) = self.index.get(&id) {
            self.rows[i].weight += weight;
        } else {
            self.index.insert(id, self.rows.len());
            self.rows.push(PaintInfluence {
                id,
                weight: 0. + weight,
            });
        }
    }
}

/// The result is aligned to the targets. An empty row means no mutation.
/// Every target sees the same initial snapshot, including other targets.
/// A failed target or neighbor refuses the entire detached plan.
pub fn paint_smooth_plan(
    snapshot: &[Vec<PaintInfluence>],
    targets: &[PaintSmoothTarget],
    neighbors: &[usize],
    strength: f64,
    catalog_count: usize,
) -> Result<Vec<Vec<PaintInfluence>>, PaintSmoothError> {
    use PaintSmoothError::*;
    validate_paint_catalog(catalog_count)?;
    if snapshot.len() > MAX_PAINT_SNAPSHOT_ROWS
        || targets.len() > MAX_PAINT_SNAPSHOT_ROWS
        || neighbors.len() > MAX_PAINT_NEIGHBOR_VISITS
    {
        return Err(Budget);
    }
    if !strength.is_finite() {
        return Err(Influence(PaintInfluenceError::NonFiniteBrush));
    }
    for row in snapshot {
        validate_paint_row(row, catalog_count)?;
    }
    if neighbors.iter().any(|&i| i >= snapshot.len()) {
        return Err(Shape);
    }
    let mut seen = vec![false; snapshot.len()];
    let mut next = 0usize;
    for target in targets {
        if target.row >= snapshot.len() || target.start != next {
            return Err(Shape);
        }
        if seen[target.row] {
            return Err(DuplicateTarget);
        }
        seen[target.row] = true;
        next = next.checked_add(target.count).ok_or(Budget)?;
        if next > neighbors.len() {
            return Err(Shape);
        }
        brush_amount(strength, target.falloff)?;
    }
    if next != neighbors.len() {
        return Err(Shape);
    }
    let mut average = OrderedWeights::default();
    let mut blended = OrderedWeights::default();
    let mut result = Vec::with_capacity(targets.len());
    for target in targets {
        let amount = brush_amount(strength, target.falloff)?;
        if amount <= EPS || target.count == 0 {
            result.push(Vec::new());
            continue;
        }
        average.clear();
        blended.clear();
        for &neighbor in &neighbors[target.start..target.start + target.count] {
            for row in &snapshot[neighbor] {
                average.add(row.id, row.weight);
            }
        }
        for row in &snapshot[target.row] {
            // The original Map.set does not add an initial zero; preserve that.
            blended.index.insert(row.id, blended.rows.len());
            blended.rows.push(PaintInfluence {
                id: row.id,
                weight: row.weight * (1. - amount),
            });
        }
        for row in &average.rows {
            blended.add(row.id, (row.weight / target.count as f64) * amount);
        }
        let total = blended.rows.iter().fold(0., |sum, row| sum + row.weight);
        if total <= EPS {
            result.push(Vec::new());
            continue;
        }
        // A stable four-element selection is equivalent to stable descending
        // sort plus truncate, without sorting a high-degree brush neighborhood.
        let mut top: Vec<PaintInfluence> = Vec::with_capacity(4);
        for row in &blended.rows {
            if row.weight <= EPS {
                continue;
            }
            let at = top
                .iter()
                .position(|other| row.weight > other.weight)
                .unwrap_or(top.len());
            if at < 4 {
                if top.len() == 4 {
                    top.pop();
                }
                top.insert(at, *row);
            }
        }
        for row in &mut top {
            row.weight /= total;
        }
        result.push(top);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn influence(id: u32, weight: f64) -> PaintInfluence {
        PaintInfluence { id, weight }
    }
    #[test]
    fn stable_top_four_pre_truncation_and_snapshot() {
        let rows = vec![
            vec![influence(0, 1.)],
            vec![
                influence(1, 0.25),
                influence(2, 0.25),
                influence(3, 0.25),
                influence(4, 0.25),
            ],
        ];
        let targets = [
            PaintSmoothTarget {
                row: 0,
                falloff: 1.,
                start: 0,
                count: 1,
            },
            PaintSmoothTarget {
                row: 1,
                falloff: 1.,
                start: 1,
                count: 1,
            },
        ];
        let out = paint_smooth_plan(&rows, &targets, &[1, 0], 0.5, 5).unwrap();
        assert_eq!(
            out[0],
            vec![
                influence(0, 0.5),
                influence(1, 0.125),
                influence(2, 0.125),
                influence(3, 0.125)
            ]
        );
        assert_eq!(
            out[1],
            vec![
                influence(0, 0.5),
                influence(1, 0.125),
                influence(2, 0.125),
                influence(3, 0.125)
            ]
        );
    }
    #[test]
    fn refuses_late_invalid_and_duplicate_target() {
        let mut rows = vec![vec![influence(0, 1.)], vec![influence(1, f64::NAN)]];
        let target = PaintSmoothTarget {
            row: 0,
            falloff: 1.,
            start: 0,
            count: 1,
        };
        assert_eq!(
            paint_smooth_plan(&rows, &[target], &[1], 0.5, 2),
            Err(PaintSmoothError::Influence(
                PaintInfluenceError::InvalidWeight
            ))
        );
        rows[1][0].weight = 1.;
        let again = PaintSmoothTarget { start: 1, ..target };
        assert_eq!(
            paint_smooth_plan(&rows, &[target, again], &[1, 1], 0.5, 2),
            Err(PaintSmoothError::DuplicateTarget)
        );
    }
}
