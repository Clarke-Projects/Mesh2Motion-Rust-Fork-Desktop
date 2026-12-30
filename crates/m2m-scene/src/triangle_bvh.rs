//! Deterministic bounded triangle AABB hierarchy. A broadphase only: leaf
//! callbacks must perform actual geometry tests. No nearest-vertex
//! approximation, altered source triangles or hidden unsafe fallback.
type V = [f64; 3];
const LEAF: usize = 8;
#[derive(Clone, Copy)]
struct Bounds {
    lo: V,
    hi: V,
}
impl Bounds {
    fn triangle(t: [V; 3], pad: f64) -> Self {
        // Explicit source tolerance plus conservative scale-relative FP64
        // arithmetic allowance (not a geometry tuning threshold).
        let pad =
            pad + 512. * f64::EPSILON * t.iter().flatten().map(|x| x.abs()).fold(0., f64::max);
        Self {
            lo: std::array::from_fn(|i| {
                (t.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min) - pad).next_down()
            }),
            hi: std::array::from_fn(|i| {
                (t.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max) + pad).next_up()
            }),
        }
    }
    fn union(self, b: Self) -> Self {
        Self {
            lo: std::array::from_fn(|i| self.lo[i].min(b.lo[i])),
            hi: std::array::from_fn(|i| self.hi[i].max(b.hi[i])),
        }
    }
    fn center(self, i: usize) -> f64 {
        0.5 * self.lo[i] + 0.5 * self.hi[i]
    }
    fn finite(self) -> bool {
        self.lo.into_iter().chain(self.hi).all(f64::is_finite)
    }
    /// Conservative outward interval slab. Parallel axes outside an expanded
    /// box refuse; finite subtraction/division is rounded outward. Overflow
    /// is deliberately treated as no pruning rather than lost triangles.
    fn ray(self, o: V, d: V, mut lo: f64, mut hi: f64) -> bool {
        for i in 0..3 {
            if d[i] == 0. {
                if o[i] < self.lo[i] || o[i] > self.hi[i] {
                    return false;
                }
                continue;
            }
            let a = (self.lo[i] - o[i]).next_down();
            let b = (self.hi[i] - o[i]).next_up();
            let (x, y) = if d[i] > 0. {
                ((a / d[i]).next_down(), (b / d[i]).next_up())
            } else {
                ((b / d[i]).next_down(), (a / d[i]).next_up())
            };
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            lo = lo.max(x);
            hi = hi.min(y);
            if lo > hi {
                return false;
            }
        }
        true
    }
    /// Downward-rounded lower bound for point distance to any member.
    fn distance_lower(self, p: V) -> f64 {
        let mut sum = 0.;
        for (i, &x) in p.iter().enumerate() {
            let d = if x < self.lo[i] {
                self.lo[i] - x
            } else if x > self.hi[i] {
                x - self.hi[i]
            } else {
                0.
            };
            let d = d.next_down().max(0.);
            let sq = (d * d).next_down().max(0.);
            sum = (sum + sq).next_down().max(0.);
        }
        if sum.is_finite() {
            sum.sqrt().next_down().max(0.)
        } else {
            0.
        }
    }
}
#[derive(Clone, Copy)]
struct Node {
    bounds: Bounds,
    start: usize,
    end: usize,
    child: Option<[usize; 2]>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Input,
    Budget,
}
/// Internal actual-work limits. Both node visits and exact triangle tests
/// count. Caller combines across all queries and returns typed refusal.
pub(crate) struct Work {
    pub pairs: usize,
    pub nodes: usize,
    max_pairs: usize,
    max_nodes: usize,
}
impl Work {
    pub(crate) fn new(max_pairs: usize, max_nodes: usize) -> Self {
        Self {
            pairs: 0,
            nodes: 0,
            max_pairs,
            max_nodes,
        }
    }
    fn node(&mut self) -> Result<(), Error> {
        self.nodes = self.nodes.checked_add(1).ok_or(Error::Budget)?;
        if self.nodes > self.max_nodes {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    fn pair(&mut self) -> Result<(), Error> {
        self.pairs = self.pairs.checked_add(1).ok_or(Error::Budget)?;
        if self.pairs > self.max_pairs {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
}
pub(crate) struct TriangleBvh {
    nodes: Vec<Node>,
    order: Vec<usize>,
}
impl TriangleBvh {
    pub(crate) fn new(triangles: &[[V; 3]], padding: f64) -> Result<Self, Error> {
        if triangles.is_empty()
            || !padding.is_finite()
            || padding < 0.
            || triangles.iter().flatten().flatten().any(|v| !v.is_finite())
        {
            return Err(Error::Input);
        }
        let bounds = triangles
            .iter()
            .map(|&t| Bounds::triangle(t, padding))
            .collect::<Vec<_>>();
        if bounds.iter().any(|b| !b.finite()) {
            return Err(Error::Input);
        }
        let mut b = Self {
            nodes: Vec::with_capacity(triangles.len().checked_mul(2).ok_or(Error::Budget)?),
            order: (0..triangles.len()).collect(),
        };
        b.build(&bounds, 0, triangles.len());
        Ok(b)
    }
    fn build(&mut self, bounds: &[Bounds], start: usize, end: usize) -> usize {
        let mut box_ = bounds[self.order[start]];
        for &i in &self.order[start + 1..end] {
            box_ = box_.union(bounds[i]);
        }
        let at = self.nodes.len();
        self.nodes.push(Node {
            bounds: box_,
            start,
            end,
            child: None,
        });
        if end - start > LEAF {
            // Stable largest centroid-span axis; ties use lower axis, then
            // original source triangle ordinal. Balance by median, so depth
            // remains logarithmic even coincident centroids.
            let span: [f64; 3] = std::array::from_fn(|axis| {
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                for &i in &self.order[start..end] {
                    let c = bounds[i].center(axis);
                    lo = lo.min(c);
                    hi = hi.max(c);
                }
                hi - lo
            });
            let mut axis = 0;
            for i in 1..3 {
                if span[i] > span[axis] {
                    axis = i;
                }
            }
            self.order[start..end].sort_by(|&a, &b| {
                bounds[a]
                    .center(axis)
                    .total_cmp(&bounds[b].center(axis))
                    .then(a.cmp(&b))
            });
            let mid = start + (end - start) / 2;
            let left = self.build(bounds, start, mid);
            let right = self.build(bounds, mid, end);
            self.nodes[at].child = Some([left, right]);
        }
        at
    }
    /// Enumerate actual leaf candidates whose parent bounds intersect the
    /// conservative finite ray interval. No approximate nearest sampling.
    pub(crate) fn ray_candidates(
        &self,
        o: V,
        d: V,
        lo: f64,
        hi: f64,
        work: &mut Work,
        mut test: impl FnMut(usize),
    ) -> Result<(), Error> {
        if o.into_iter().chain(d).any(|x| !x.is_finite())
            || !lo.is_finite()
            || !hi.is_finite()
            || lo > hi
        {
            return Err(Error::Input);
        }
        let mut todo = vec![0];
        while let Some(i) = todo.pop() {
            work.node()?;
            let n = self.nodes[i];
            if !n.bounds.ray(o, d, lo, hi) {
                continue;
            }
            if let Some([a, b]) = n.child {
                todo.push(b);
                todo.push(a)
            } else {
                for &j in &self.order[n.start..n.end] {
                    work.pair()?;
                    test(j);
                }
            }
        }
        Ok(())
    }
    /// Exact distance from leaf callback; branch bound uses real triangles'
    /// box lower bounds and currently measured *triangle* distance upper
    /// bound. Equality is never pruned, even though only distance is returned.
    pub(crate) fn nearest_distance(
        &self,
        p: V,
        work: &mut Work,
        mut distance: impl FnMut(usize) -> f64,
    ) -> Result<f64, Error> {
        if p.iter().any(|x| !x.is_finite()) {
            return Err(Error::Input);
        }
        let mut best = f64::INFINITY;
        let mut todo = vec![0];
        while let Some(i) = todo.pop() {
            work.node()?;
            let n = self.nodes[i];
            if n.bounds.distance_lower(p) > best.next_up() {
                continue;
            }
            if let Some([a, b]) = n.child {
                let da = self.nodes[a].bounds.distance_lower(p);
                let db = self.nodes[b].bounds.distance_lower(p);
                if da <= db {
                    todo.push(b);
                    todo.push(a)
                } else {
                    todo.push(a);
                    todo.push(b)
                }
            } else {
                for &j in &self.order[n.start..n.end] {
                    work.pair()?;
                    let d = distance(j);
                    if !d.is_finite() || d < 0. {
                        return Err(Error::Input);
                    }
                    best = best.min(d);
                }
            }
        }
        if !best.is_finite() {
            Err(Error::Input)
        } else {
            Ok(best)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_conservative_ray_and_distance_budget() {
        let t = (0..128)
            .map(|i| {
                let x = f64::from(i);
                [[x, 0., 0.], [x, 1., 0.], [x, 0., 1.]]
            })
            .collect::<Vec<_>>();
        let b = TriangleBvh::new(&t, 1e-12).unwrap();
        let mut w = Work::new(128, 256);
        let mut got = Vec::new();
        b.ray_candidates([32.5, 0.2, 0.2], [1., 0., 0.], 0., 0.51, &mut w, |i| {
            got.push(i)
        })
        .unwrap();
        assert!(got.contains(&33));
        assert!(!got.contains(&0));
        assert!(w.pairs < 128);
        let mut w = Work::new(128, 256);
        let nearest = b
            .nearest_distance([33.1, 0.2, 0.2], &mut w, |i| (33.1 - i as f64).abs())
            .unwrap();
        assert!((nearest - 0.1).abs() < 1e-12);
        assert!(w.pairs < 128);
        assert!(matches!(
            b.ray_candidates(
                [0., 0., 0.],
                [1., 0., 0.],
                0.,
                200.,
                &mut Work::new(1, 256),
                |_| {}
            ),
            Err(Error::Budget)
        ));
    }
}
