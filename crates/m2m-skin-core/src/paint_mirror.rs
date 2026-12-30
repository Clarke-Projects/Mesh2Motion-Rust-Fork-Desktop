//! Numerical counterpart matching for weight-paint mirroring.
//! Bounds and positions are actual caller observations, including morph-aware
//! Three bounds. No scene ownership, geometry mutation or history.
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintMirrorBudget {
    pub max_vertices: usize,
    /// Counts all bucket neighborhood visits and actual candidate comparisons.
    pub max_operations: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintMirrorError {
    VertexBudget,
    EmptyGeometry,
    Bounds,
    NonFinitePosition { vertex: usize },
    NumericRange,
    OperationBudget,
    Allocation,
}
#[derive(Debug, Clone, PartialEq)]
pub struct PaintMirror {
    pub center_x: f64,
    pub counterparts: Vec<Option<u32>>,
}

fn spend(remaining: &mut usize) -> Result<(), PaintMirrorError> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or(PaintMirrorError::OperationBudget)?;
    Ok(())
}

// JS Math.round ties toward +infinity; the string key makes -0 and 0 equal.
// Do not use (value + .5).floor(), which can round just-below-half upward.
fn rounded_key(value: f64) -> Result<u64, PaintMirrorError> {
    if !value.is_finite() {
        return Err(PaintMirrorError::NumericRange);
    }
    let floor = value.floor();
    let rounded = if value - floor >= 0.5 {
        floor + 1.
    } else {
        floor
    };
    Ok(if rounded == 0. { 0 } else { rounded.to_bits() })
}
fn key(position: [f64; 3], cell: f64) -> Result<[u64; 3], PaintMirrorError> {
    Ok([
        rounded_key(position[0] / cell)?,
        rounded_key(position[1] / cell)?,
        rounded_key(position[2] / cell)?,
    ])
}
fn side(value: f64) -> i8 {
    if value > 0. {
        1
    } else if value < 0. {
        -1
    } else {
        0
    }
}

pub fn paint_mirror(
    positions: &[[f64; 3]],
    minimum: [f64; 3],
    maximum: [f64; 3],
    budget: PaintMirrorBudget,
) -> Result<PaintMirror, PaintMirrorError> {
    use PaintMirrorError::*;
    if positions.is_empty() {
        return Err(EmptyGeometry);
    }
    if positions.len() > budget.max_vertices || u32::try_from(positions.len()).is_err() {
        return Err(VertexBudget);
    }
    if (0..3).any(|axis| {
        !minimum[axis].is_finite() || !maximum[axis].is_finite() || minimum[axis] > maximum[axis]
    }) {
        return Err(Bounds);
    }
    let center_x = (minimum[0] + maximum[0]) / 2.;
    let [x, y, z] = std::array::from_fn(|axis| maximum[axis] - minimum[axis]);
    let length = (x * x + y * y + z * z).sqrt();
    let cell = (length * 0.0015).max(1e-6);
    let distance_limit = cell * cell;
    if !center_x.is_finite()
        || !length.is_finite()
        || !cell.is_finite()
        || !distance_limit.is_finite()
    {
        return Err(NumericRange);
    }
    let mut buckets: HashMap<[u64; 3], Vec<u32>> = HashMap::new();
    for (i, &p) in positions.iter().enumerate() {
        if !p.iter().all(|v| v.is_finite()) {
            return Err(NonFinitePosition { vertex: i });
        }
        let k = key(p, cell)?;
        if !buckets.contains_key(&k) {
            buckets.try_reserve(1).map_err(|_| Allocation)?;
        }
        let bucket = buckets.entry(k).or_default();
        bucket.try_reserve(1).map_err(|_| Allocation)?;
        bucket.push(i as u32);
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(positions.len())
        .map_err(|_| Allocation)?;
    let mut remaining = budget.max_operations;
    for (i, &[x, y, z]) in positions.iter().enumerate() {
        if (x - center_x).abs() <= cell {
            result.push(None);
            continue;
        }
        let mirrored_x = 2. * center_x - x;
        let source_side = side(x - center_x);
        let mut best = None;
        let mut best_distance = distance_limit;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    spend(&mut remaining)?;
                    let k = key(
                        [
                            mirrored_x + f64::from(dx) * cell,
                            y + f64::from(dy) * cell,
                            z + f64::from(dz) * cell,
                        ],
                        cell,
                    )?;
                    if let Some(bucket) = buckets.get(&k) {
                        for &candidate in bucket {
                            spend(&mut remaining)?;
                            let c = candidate as usize;
                            if c == i || side(positions[c][0] - center_x) == source_side {
                                continue;
                            }
                            let ddx = positions[c][0] - mirrored_x;
                            let ddy = positions[c][1] - y;
                            let ddz = positions[c][2] - z;
                            let distance = ddx * ddx + ddy * ddy + ddz * ddz;
                            if distance < best_distance {
                                best_distance = distance;
                                best = Some(candidate);
                            }
                        }
                    }
                }
            }
        }
        result.push(best);
    }
    Ok(PaintMirror {
        center_x,
        counterparts: result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn javascript_rounding_and_canonical_zero() {
        assert_eq!(rounded_key(-0.5), Ok(0));
        assert_eq!(rounded_key(-0.0), Ok(0));
        assert_eq!(rounded_key(0.49999999999999994), Ok(0));
        assert_eq!(rounded_key(-1.5), Ok((-1.0f64).to_bits()));
        assert_eq!(rounded_key(0.5), Ok(1.0f64.to_bits()));
    }
    #[test]
    fn first_tie_and_cost_budget() {
        let p = [[-1., 0., 0.], [1., 0., 0.], [1., 0., 0.], [-1., 0., 0.]];
        let b = PaintMirrorBudget {
            max_vertices: 4,
            max_operations: 1000,
        };
        assert_eq!(
            paint_mirror(&p, [-1., 0., 0.], [1., 0., 0.], b)
                .unwrap()
                .counterparts,
            vec![Some(1), Some(0), Some(0), Some(1)]
        );
        assert_eq!(
            paint_mirror(
                &p,
                [-1., 0., 0.],
                [1., 0., 0.],
                PaintMirrorBudget {
                    max_operations: 3,
                    ..b
                }
            ),
            Err(PaintMirrorError::OperationBudget)
        );
    }
}
