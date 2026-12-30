//! Shared static morph export attribute adapter. Positions and
//! direction deltas are transformed by the same source attachment and
//! subsequent rigid editor rotation as the base geometry, not normalized
//! independently (which would alter their magnitudes).
use m2m_scene::Affine64;
#[derive(Clone, Debug)]
pub(crate) struct MorphRows {
    pub positions: Option<Vec<[f32; 3]>>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub tangents: Option<Vec<[f32; 3]>>,
}
fn finite(v: [f64; 3]) -> Result<[f32; 3], String> {
    let a = v.map(|v| v as f32);
    if a.iter().all(|v| v.is_finite()) {
        Ok(a)
    } else {
        Err("Morph offset outside finite Float32 range".into())
    }
}
fn length(v: [f64; 3]) -> Result<f64, String> {
    let x = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if x.is_finite() && x > 1e-14 {
        Ok(x)
    } else {
        Err("Degenerate transformed morph basis".into())
    }
}
fn normal_raw(inv: Affine64, n: [f64; 3]) -> [f64; 3] {
    let m = inv.0;
    [
        m[0] * n[0] + m[1] * n[1] + m[2] * n[2],
        m[3] * n[0] + m[4] * n[1] + m[5] * n[2],
        m[6] * n[0] + m[7] * n[1] + m[8] * n[2],
    ]
}
/// Transform deltas so they remain coefficients relative to the equally
/// transformed, unit-normalized base normal and tangent. This guarantees
/// normalize(base' + w*delta') equals normalize(A(base + w*delta)) even
/// under nonuniform source transforms. The later editor transform is rigid.
pub(crate) fn project_delta_rows(
    world: Affine64,
    base_normals: Option<&[[f64; 3]]>,
    base_tangents: Option<&[[f64; 4]]>,
    positions: Option<&[[f64; 3]]>,
    normals: Option<&[[f64; 3]]>,
    tangents: Option<&[[f64; 3]]>,
    count: usize,
) -> Result<MorphRows, String> {
    let transform = |rows: &[[f64; 3]], f: &dyn Fn(usize, [f64; 3]) -> Result<[f32; 3], String>| {
        if rows.len() != count {
            return Err("Morph corner row extent".into());
        }
        rows.iter()
            .enumerate()
            .map(|(i, &r)| f(i, r))
            .collect::<Result<Vec<_>, String>>()
    };
    if positions.is_none() && normals.is_none() && tangents.is_none() {
        return Err("Morph target has no represented attributes".into());
    }
    let inv = world.inverse().ok_or("Singular morph source transform")?;
    let p = positions
        .map(|v| transform(v, &|_, d| finite(world.transform_vector(d))))
        .transpose()?;
    let n = normals
        .map(|v| {
            transform(v, &|i, d| {
                let base = *base_normals
                    .and_then(|rows| rows.get(i))
                    .ok_or("Morph normal requires matching authored base normal")?;
                let l = length(normal_raw(inv, base))?;
                finite(normal_raw(inv, d).map(|v| v / l))
            })
        })
        .transpose()?;
    let t = tangents
        .map(|v| {
            transform(v, &|i, d| {
                let &[x, y, z, _] = base_tangents
                    .and_then(|rows| rows.get(i))
                    .ok_or("Morph tangent requires matching authored base tangent")?;
                let l = length(world.transform_vector([x, y, z]))?;
                finite(world.transform_vector(d).map(|v| v / l))
            })
        })
        .transpose()?;
    Ok(MorphRows {
        positions: p,
        normals: n,
        tangents: t,
    })
}
/// Evaluate exactly one static flattened surface row using the canonical
/// scene additive law. Only direction rows with authored deltas normalize.
pub(crate) fn evaluate_static_row(
    base: [f64; 3],
    targets: &[MorphRows],
    weights: &[f64],
    row: usize,
    semantic: u8,
) -> Result<[f64; 3], String> {
    if targets.len() != weights.len() {
        return Err("Morph slot count mismatch".into());
    }
    if semantic > 2 {
        return Err("Unknown morph semantic".into());
    }
    fn rows(target: &MorphRows, semantic: u8) -> Option<&[[f32; 3]]> {
        match semantic {
            0 => target.positions.as_deref(),
            1 => target.normals.as_deref(),
            _ => target.tangents.as_deref(),
        }
    }
    let mut changed = false;
    for (target, &weight) in targets.iter().zip(weights) {
        if !weight.is_finite() {
            return Err("Nonfinite static morph weight".into());
        }
        if let Some(values) = rows(target, semantic) {
            let delta = values.get(row).ok_or("Morph row missing")?;
            changed |= weight != 0. && *delta != [0.; 3];
        }
    }
    if !changed {
        return Ok(base);
    }
    let out = m2m_scene::evaluate_morph_deltas(
        base,
        targets.iter().zip(weights).map(|(target, &weight)| {
            (
                weight,
                rows(target, semantic).map(|v| v[row].map(f64::from)),
            )
        }),
    )
    .ok_or("Nonfinite static morphed row")?;
    if semantic == 0 {
        return Ok(out);
    }
    let l = length(out)?;
    Ok(out.map(|v| v / l))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonuniform_normal_delta_uses_base_length_not_delta_length() {
        let world = Affine64([2., 0., 0., 0., 3., 0., 0., 0., 4., 5., 6., 7.]);
        let out = project_delta_rows(
            world,
            Some(&[[0., 0., 1.]]),
            Some(&[[1., 0., 0., 1.]]),
            Some(&[[1., 2., 3.]]),
            Some(&[[1., 0., 0.]]),
            Some(&[[0., 1., 0.]]),
            1,
        )
        .unwrap();
        assert_eq!(out.positions.unwrap(), [[2., 6., 12.]]);
        assert_eq!(out.normals.unwrap(), [[2., 0., 0.]]);
        assert_eq!(out.tangents.unwrap(), [[0., 1.5, 0.]]);
    }
}
