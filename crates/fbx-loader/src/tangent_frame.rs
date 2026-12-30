//! One source/target tangent-frame authority for orthonormal, authored UV0
//! frames. FBX stores tangent and binormal; glTF carries tangent plus sign.
//! No missing axes, invalid sign or degenerate frames are synthesized.
pub type Direction = [f64; 3];
fn dot(a: Direction, b: Direction) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: Direction, b: Direction) -> Direction {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
const TOL: f64 = 2e-4;
fn unit(v: Direction) -> Result<Direction, &'static str> {
    let l = dot(v, v).sqrt();
    if !l.is_finite() || (l - 1.).abs() > TOL {
        return Err("tangent frame requires finite unit axes");
    }
    Ok(v.map(|x| x / l))
}
pub fn authored_to_gltf(
    n: Direction,
    t: Direction,
    b: Direction,
) -> Result<[f64; 4], &'static str> {
    let (n, t, b) = (unit(n)?, unit(t)?, unit(b)?);
    let w = dot(cross(n, t), b);
    if dot(n, t).abs() > TOL
        || dot(n, b).abs() > TOL
        || dot(t, b).abs() > TOL
        || (w.abs() - 1.).abs() > TOL
    {
        return Err("nonorthogonal authored tangent frame");
    }
    Ok([t[0], t[1], t[2], w.signum()])
}
pub fn gltf_to_authored(
    n: Direction,
    [x, y, z, w]: [f64; 4],
) -> Result<(Direction, Direction), &'static str> {
    if w != 1. && w != -1. {
        return Err("tangent handedness must be +1 or -1");
    }
    let (n, t) = (unit(n)?, unit([x, y, z])?);
    if dot(n, t).abs() > TOL {
        return Err("nonorthogonal normal and tangent");
    }
    let c = cross(n, t);
    let b = unit(c)?.map(|v| w * v);
    authored_to_gltf(n, t, b)?;
    Ok((t, b))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mirrored_and_unit_validation() {
        for w in [-1., 1.] {
            let (t, b) = gltf_to_authored([0., 0., 1.], [1., 0., 0., w]).unwrap();
            assert_eq!(
                authored_to_gltf([0., 0., 1.], t, b).unwrap(),
                [1., 0., 0., w]
            );
        }
        assert!(gltf_to_authored([0., 0., 1.], [1., 0., 0., 0.]).is_err());
        assert!(authored_to_gltf([0., 0., 1.], [1., 0., 0.], [1., 0., 0.]).is_err());
    }
}
