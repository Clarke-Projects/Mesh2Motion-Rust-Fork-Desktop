//! Numeric brush kernel. Actual posed/world Three vertices, camera observations,
//! normal matrix, surface topology and stroke's prior weights are host inputs.
//! No DOM, ray picking, persistent geometry or undo authority here.
use std::collections::HashMap;
pub type Point = [f64; 3];
pub const MAX_BRUSH_VERTICES: usize = 1_000_000;
pub const MAX_SURFACE_VISITS: usize = 6_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrushError {
    NonFinite,
    Shape,
    Budget,
}
fn finite(p: Point) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add_scaled(a: Point, b: Point, t: f64) -> Point {
    [a[0] + b[0] * t, a[1] + b[1] * t, a[2] + b[2] * t]
}
fn normalize(p: Point) -> Result<Point, BrushError> {
    let len = dot(p, p).sqrt();
    if !len.is_finite() {
        return Err(BrushError::NonFinite);
    }
    let factor = 1. / if len == 0. { 1. } else { len };
    Ok(p.map(|v| v * factor))
}
fn clamp01(x: f64) -> f64 {
    if x <= 0. {
        0.
    } else {
        x.min(1.)
    }
}

/// The actual CSS draw rectangle, not the whole window, determines ray NDC.
pub fn pointer_component(
    value: f64,
    start: f64,
    size: f64,
    vertical: bool,
) -> Result<f64, BrushError> {
    if ![value, start, size].iter().all(|v| v.is_finite()) || size <= 0. {
        return Err(BrushError::Shape);
    }
    let fraction = (value - start) / size;
    let result = if vertical {
        -fraction * 2. + 1.
    } else {
        fraction * 2. - 1.
    };
    if !result.is_finite() {
        return Err(BrushError::NonFinite);
    }
    Ok(result)
}

/// The host observes the actual JS perspective tangent and CSS viewport height.
/// Keeping the browser's transcendental rounding preserves exact old Three
/// radius data while Rust owns the dot product, projection and multiplication.
pub fn world_radius(
    camera: Point,
    point: Point,
    forward: Point,
    tangent: f64,
    height: f64,
    radius_px: f64,
) -> Result<f64, BrushError> {
    if !finite(camera)
        || !finite(point)
        || !finite(forward)
        || ![tangent, height, radius_px].iter().all(|v| v.is_finite())
    {
        return Err(BrushError::NonFinite);
    }
    let depth = dot(sub(point, camera), forward);
    if !depth.is_finite() {
        return Err(BrushError::NonFinite);
    }
    if depth <= 0. {
        return Ok(0.);
    }
    let result = radius_px * (2. * depth * tangent / height.max(1.));
    if !result.is_finite() {
        return Err(BrushError::NonFinite);
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy)]
pub enum BrushFacing {
    SkinnedDepth,
    StaticNormal([f64; 9]),
    Unrestricted,
}
#[derive(Debug, Clone, Copy)]
pub struct BrushFrame {
    center: Point,
    previous: Option<Point>,
    sweep: Point,
    length_sq: f64,
    ray: Point,
    radius: f64,
    facing: BrushFacing,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushIncrement {
    pub absolute: f64,
    pub delta: f64,
}
impl BrushFrame {
    pub fn new(
        center: Point,
        previous: Option<Point>,
        camera: Point,
        radius: f64,
        facing: BrushFacing,
    ) -> Result<Self, BrushError> {
        if !finite(center)
            || !finite(camera)
            || previous.is_some_and(|p| !finite(p))
            || !radius.is_finite()
        {
            return Err(BrushError::NonFinite);
        }
        if radius <= 0. {
            return Err(BrushError::Shape);
        }
        if let BrushFacing::StaticNormal(m) = facing {
            if !m.iter().all(|x| x.is_finite()) {
                return Err(BrushError::NonFinite);
            }
        }
        let sweep = previous.map_or([0.; 3], |p| sub(center, p));
        let length_sq = dot(sweep, sweep);
        if !length_sq.is_finite() {
            return Err(BrushError::NonFinite);
        }
        let ray = normalize(sub(center, camera))?;
        Ok(Self {
            center,
            previous,
            sweep,
            length_sq,
            ray,
            radius,
            facing,
        })
    }
    /// Exact Three arithmetic order (including reciprocal-based normalization)
    /// for one observed vertex. The caller stages every chunk before writing
    /// any history, geometry or last-dab state.
    pub fn increment(
        &self,
        point: Point,
        normal: Point,
        surface: f64,
        prior: f64,
    ) -> Result<Option<BrushIncrement>, BrushError> {
        if !finite(point) || !surface.is_finite() || !prior.is_finite() {
            return Err(BrushError::NonFinite);
        }
        if !(0. ..=1.).contains(&surface) || !(0. ..=1.).contains(&prior) {
            return Err(BrushError::Shape);
        }
        let closest = match self.previous {
            Some(p) if self.length_sq > 1e-12 => {
                let fraction = dot(sub(point, p), self.sweep) / self.length_sq;
                if !fraction.is_finite() {
                    return Err(BrushError::NonFinite);
                }
                add_scaled(p, self.sweep, clamp01(fraction))
            }
            _ => self.center,
        };
        let offset = sub(point, closest);
        let distance = dot(offset, offset).sqrt();
        if !distance.is_finite() {
            return Err(BrushError::NonFinite);
        }
        if distance > self.radius && surface <= 0. {
            return Ok(None);
        }
        if surface <= 0. {
            match self.facing {
                BrushFacing::SkinnedDepth => {
                    let depth = dot(offset, self.ray);
                    if !depth.is_finite() {
                        return Err(BrushError::NonFinite);
                    }
                    if depth > self.radius * 0.5 {
                        return Ok(None);
                    }
                }
                BrushFacing::StaticNormal(m) => {
                    if !finite(normal) {
                        return Err(BrushError::NonFinite);
                    }
                    let [x, y, z] = normal;
                    let transformed = [
                        m[0] * x + m[3] * y + m[6] * z,
                        m[1] * x + m[4] * y + m[7] * z,
                        m[2] * x + m[5] * y + m[8] * z,
                    ];
                    let direction = dot(normalize(transformed)?, self.ray);
                    if !direction.is_finite() {
                        return Err(BrushError::NonFinite);
                    }
                    if direction > -0.05 {
                        return Ok(None);
                    }
                }
                BrushFacing::Unrestricted => {}
            }
        }
        let t = (1. - distance / self.radius).max(0.);
        let absolute = (t * t * (3. - 2. * t)).max(surface);
        if !absolute.is_finite() {
            return Err(BrushError::NonFinite);
        }
        if absolute <= prior + 1e-4 {
            return Ok(None);
        }
        Ok(Some(BrushIncrement {
            absolute,
            delta: absolute - prior,
        }))
    }
}

/// Actual original Three Triangle.getBarycoord: c-a, b-a, point-a;
/// denominator exactly zero is a degenerate/no-seed triangle.
fn barycentric(point: Point, world: [Point; 3]) -> Result<Option<Point>, BrushError> {
    if !finite(point) || world.iter().any(|&p| !finite(p)) {
        return Err(BrushError::NonFinite);
    }
    let [a, b, c] = world;
    let v0 = sub(c, a);
    let v1 = sub(b, a);
    let v2 = sub(point, a);
    let dot00 = dot(v0, v0);
    let dot01 = dot(v0, v1);
    let dot02 = dot(v0, v2);
    let dot11 = dot(v1, v1);
    let dot12 = dot(v1, v2);
    let denom = dot00 * dot11 - dot01 * dot01;
    if !denom.is_finite() {
        return Err(BrushError::NonFinite);
    }
    if denom == 0. {
        return Ok(None);
    }
    let inv = 1. / denom;
    let u = (dot11 * dot02 - dot01 * dot12) * inv;
    let v = (dot00 * dot12 - dot01 * dot02) * inv;
    let weights = [1. - u - v, v, u];
    if !finite(weights) {
        return Err(BrushError::NonFinite);
    }
    Ok(Some(weights))
}

/// Face order and live Rust adjacency order are observed, not rederived.
/// Each face corner may have been strengthened by an earlier corner before it
/// spreads half of its CURRENT influence, as in the actual old JS Map.
pub fn surface_falloffs(
    count: usize,
    triangle: [usize; 3],
    world: [Point; 3],
    hit: Point,
    neighbors: [&[usize]; 3],
) -> Result<Vec<(usize, f64)>, BrushError> {
    if count > MAX_BRUSH_VERTICES
        || neighbors
            .iter()
            .try_fold(0usize, |sum, n| sum.checked_add(n.len()))
            .is_none_or(|sum| sum > MAX_SURFACE_VISITS)
    {
        return Err(BrushError::Budget);
    }
    if triangle.iter().any(|&i| i >= count)
        || neighbors.iter().any(|n| n.iter().any(|&i| i >= count))
    {
        return Err(BrushError::Shape);
    }
    let Some(bary) = barycentric(hit, world)? else {
        return Ok(Vec::new());
    };
    let mut order = Vec::<(usize, f64)>::new();
    let mut indices = HashMap::<usize, usize>::new();
    fn set(
        order: &mut Vec<(usize, f64)>,
        indices: &mut HashMap<usize, usize>,
        key: usize,
        value: f64,
    ) {
        if let Some(&i) = indices.get(&key) {
            order[i].1 = value;
        } else {
            indices.insert(key, order.len());
            order.push((key, value));
        }
    }
    for i in 0..3 {
        let w = clamp01(bary[i]);
        if w > 0. {
            set(&mut order, &mut indices, triangle[i], w);
        }
    }
    for i in 0..3 {
        let value = indices.get(&triangle[i]).map_or(0., |&j| order[j].1) * 0.5;
        if value <= 0. {
            continue;
        }
        for &neighbor in neighbors[i] {
            let previous = indices.get(&neighbor).map_or(0., |&j| order[j].1);
            set(&mut order, &mut indices, neighbor, previous.max(value));
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swept_dab_depth_and_prior() {
        let frame = BrushFrame::new(
            [2., 0., 0.],
            Some([0., 0., 0.]),
            [0., 0., 5.],
            1.,
            BrushFacing::SkinnedDepth,
        )
        .unwrap();
        assert_eq!(
            frame.increment([1., 0., 0.], [0.; 3], 0., 0.2).unwrap(),
            Some(BrushIncrement {
                absolute: 1.,
                delta: 0.8
            })
        );
        assert_eq!(
            frame.increment([1., 0., 0.], [0.; 3], 0., 1.).unwrap(),
            None
        );
        let frame =
            BrushFrame::new([0.; 3], None, [0., 0., 5.], 1., BrushFacing::SkinnedDepth).unwrap();
        assert_eq!(
            frame.increment([0., 0., -0.8], [0.; 3], 0., 0.).unwrap(),
            None
        );
        assert!(frame
            .increment([0., 0., -0.8], [0.; 3], 0.5, 0.)
            .unwrap()
            .is_some());
    }
    #[test]
    fn surface_exact_order_and_degenerate() {
        let world = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let out = surface_falloffs(
            4,
            [0, 1, 2],
            world,
            [0.25, 0.25, 0.],
            [&[1, 2], &[0, 2, 3], &[0, 1, 3]],
        )
        .unwrap();
        assert_eq!(out, vec![(0, 0.5), (1, 0.25), (2, 0.25), (3, 0.125)]);
        assert!(
            surface_falloffs(3, [0, 1, 2], [[0.; 3]; 3], [0.; 3], [&[], &[], &[]])
                .unwrap()
                .is_empty()
        );
    }
}
