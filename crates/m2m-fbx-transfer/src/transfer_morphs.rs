//! Source morph DTO projection in exactly the existing deindexed triangle
//! corner order. Canonical geometry owns sparse point and corner semantics.
use crate::TransferError;
use m2m_scene::Primitive;
use serde::Serialize;
#[derive(Debug, Serialize)]
pub struct TransferMorphTarget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positions: Option<Vec<[f64; 3]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normals: Option<Vec<[f64; 3]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangents: Option<Vec<[f64; 3]>>,
}
const MAX_EXPANDED_MORPH_ROWS: usize = 4_000_000;
pub fn transfer_morphs(
    p: &Primitive,
    budget: &mut usize,
) -> Result<Vec<TransferMorphTarget>, TransferError> {
    let corners = p
        .triangles
        .len()
        .checked_mul(3)
        .ok_or(TransferError::ResourceLimit)?;
    p.morph_targets
        .iter()
        .map(|m| {
            let fields = usize::from(m.position_deltas.is_some())
                + usize::from(m.corner_normal_deltas.is_some())
                + usize::from(m.corner_tangent_deltas.is_some());
            let rows = corners
                .checked_mul(fields)
                .ok_or(TransferError::ResourceLimit)?;
            *budget = budget
                .checked_add(rows)
                .filter(|n| *n <= MAX_EXPANDED_MORPH_ROWS)
                .ok_or(TransferError::ResourceLimit)?;
            if fields == 0 {
                return Err(TransferError::Invalid("empty source morph target"));
            }
            let expand = |data: &[[f64; 3]], point: bool| {
                p.triangles
                    .iter()
                    .flatten()
                    .map(|&c| {
                        let c = c as usize;
                        let i = if point {
                            *p.corner_to_position
                                .get(c)
                                .ok_or(TransferError::Invalid("morph corner reference"))?
                                as usize
                        } else {
                            c
                        };
                        let v = *data
                            .get(i)
                            .ok_or(TransferError::Invalid("morph delta index"))?;
                        if v.iter().any(|v| !v.is_finite() || !(*v as f32).is_finite()) {
                            return Err(TransferError::Invalid(
                                "nonfinite or unrepresentable source morph delta",
                            ));
                        }
                        Ok(v)
                    })
                    .collect::<Result<Vec<_>, TransferError>>()
            };
            Ok(TransferMorphTarget {
                positions: m
                    .position_deltas
                    .as_deref()
                    .map(|v| expand(v, true))
                    .transpose()?,
                normals: m
                    .corner_normal_deltas
                    .as_deref()
                    .map(|v| expand(v, false))
                    .transpose()?,
                tangents: m
                    .corner_tangent_deltas
                    .as_deref()
                    .map(|v| expand(v, false))
                    .transpose()?,
            })
        })
        .collect()
}
