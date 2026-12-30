//! Detached weight-paint add/subtract arithmetic. Numeric IDs are exact
//! observed name identities, not invented bone indexes. Host owns geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintInfluence {
    pub id: u32,
    pub weight: f64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintMode {
    Add,
    Subtract,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintInfluenceError {
    Catalog,
    Shape,
    InvalidIdentity,
    DuplicateIdentity,
    InvalidWeight,
    NonFiniteBrush,
}
const EPS: f64 = 1e-6;

pub(crate) fn validate_paint_catalog(catalog_count: usize) -> Result<(), PaintInfluenceError> {
    if !(1..=65536).contains(&catalog_count) {
        return Err(PaintInfluenceError::Catalog);
    }
    Ok(())
}

pub(crate) fn brush_amount(strength: f64, falloff: f64) -> Result<f64, PaintInfluenceError> {
    let product = strength * falloff;
    if !strength.is_finite() || !falloff.is_finite() || !product.is_finite() {
        return Err(PaintInfluenceError::NonFiniteBrush);
    }
    // JS Math.max(0, -0) returns positive zero.
    Ok(if product <= 0. { 0. } else { product.min(1.) })
}

pub(crate) fn validate_paint_row(
    current: &[PaintInfluence],
    catalog_count: usize,
) -> Result<(), PaintInfluenceError> {
    use PaintInfluenceError::*;
    if current.len() > 4 {
        return Err(Shape);
    }
    for (i, row) in current.iter().enumerate() {
        if row.id as usize >= catalog_count {
            return Err(InvalidIdentity);
        }
        if current[..i].iter().any(|r| r.id == row.id) {
            return Err(DuplicateIdentity);
        }
        // Observed name map: up to four valid geometry slots can share a name.
        if !row.weight.is_finite() || !(0. ..=4.).contains(&row.weight) {
            return Err(InvalidWeight);
        }
    }
    Ok(())
}

/// Preserve actual JS operation order, filtering and stable descending top-four
/// (the host's final attribute publication separately normalizes kept rows).
pub fn paint_influence_plan(
    current: &[PaintInfluence],
    target_id: u32,
    fallback: Option<u32>,
    strength: f64,
    falloff: f64,
    mode: PaintMode,
    catalog_count: usize,
) -> Result<Vec<PaintInfluence>, PaintInfluenceError> {
    use PaintInfluenceError::*;
    validate_paint_catalog(catalog_count)?;
    if target_id as usize >= catalog_count
        || fallback.is_some_and(|id| id as usize >= catalog_count)
    {
        return Err(InvalidIdentity);
    }
    let amount = brush_amount(strength, falloff)?;
    validate_paint_row(current, catalog_count)?;
    let old = current
        .iter()
        .find(|r| r.id == target_id)
        .map_or(0., |r| r.weight);
    let requested = match mode {
        PaintMode::Add => old + (1. - old) * amount,
        PaintMode::Subtract => old * (1. - amount),
    };
    let target = requested.clamp(0., 1.);
    if target >= 1. - EPS {
        return Ok(vec![PaintInfluence {
            id: target_id,
            weight: 1.,
        }]);
    }
    let mut others: Vec<_> = current
        .iter()
        .copied()
        .filter(|r| r.id != target_id && r.weight > 0.)
        .collect();
    let mut sum = 0.;
    for row in &others {
        sum += row.weight;
    }
    if sum <= 0. {
        if let Some(id) = fallback {
            others.push(PaintInfluence { id, weight: 1. });
            sum = 1.;
        } else if target <= EPS {
            return Ok(Vec::new());
        }
    }
    let mut result = Vec::with_capacity(5);
    if target > EPS {
        result.push(PaintInfluence {
            id: target_id,
            weight: target,
        });
    }
    let remaining = 1. - target;
    if sum > 0. {
        for row in others {
            let weight = (row.weight / sum) * remaining;
            if weight > EPS {
                result.push(PaintInfluence { id: row.id, weight });
            }
        }
    }
    // Rust stable sort equals modern JS Array.sort for exact ties.
    result.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    result.truncate(4);
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_top_four_and_parent_fallback() {
        let rows = [1, 2, 3, 4].map(|id| PaintInfluence { id, weight: 0.25 });
        let out = paint_influence_plan(&rows, 5, Some(1), 0.2, 1., PaintMode::Add, 8).unwrap();
        assert_eq!(
            out.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![5, 1, 2, 3]
        );
        assert_eq!(
            out.iter().map(|r| r.weight.to_bits()).collect::<Vec<_>>(),
            vec![0.2f64.to_bits(); 4]
        );
        let out = paint_influence_plan(
            &[PaintInfluence { id: 5, weight: 1. }],
            5,
            Some(3),
            0.5,
            1.,
            PaintMode::Subtract,
            8,
        )
        .unwrap();
        assert_eq!(
            out,
            vec![
                PaintInfluence { id: 5, weight: 0.5 },
                PaintInfluence { id: 3, weight: 0.5 }
            ]
        );
        assert_eq!(
            paint_influence_plan(
                &[PaintInfluence {
                    id: 5,
                    weight: f64::NAN
                }],
                5,
                Some(3),
                0.5,
                1.,
                PaintMode::Subtract,
                8
            ),
            Err(PaintInfluenceError::InvalidWeight)
        );
    }
}
