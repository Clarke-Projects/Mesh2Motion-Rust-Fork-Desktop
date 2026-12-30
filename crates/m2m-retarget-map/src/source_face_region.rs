//! Read-only exact source-index face selection. Never weld coincident positions,
//! cross an unsupported nonmanifold edge, or infer semantic ownership from skin
//! weights. The caller owns immutable source-scope identity and explicit review.
//! This module changes only a transient set of original triangle ordinals.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
const MAX_FACES: usize = 250_000;
const MAX_POSITIONS: usize = 250_000;
const MAX_RINGS: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub positions: [u32; 3],
    pub material: Option<u32>,
    /// Optional source area-independent mean of explicit support joint weights
    /// at the three source points. Not an anatomy probability.
    pub membership: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrowthPolicy {
    pub same_material: bool,
    pub min_membership: Option<f64>,
    pub max_membership_delta: Option<f64>,
    pub max_normal_angle_degrees: Option<f64>,
    pub max_faces: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    ResourceLimit,
    InvalidGeometry,
    InvalidMembership,
    InvalidPolicy,
    InvalidFace,
    DegenerateFace,
    DuplicateFace,
    SeedRequired,
    Disconnected,
    NotAdjacent,
    GrowthBoundary,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    /// Counts adjacency attempts, not distinct rejected faces.
    pub open_edges: usize,
    pub nonmanifold_edges: usize,
    pub degenerate_edges: usize,
    pub material: usize,
    pub membership: usize,
    pub weight_delta: usize,
    pub normal_angle: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Boundary,
    Nonmanifold,
    Degenerate,
    Neighbor(u32),
}
#[derive(Clone, Debug)]
pub struct RegionMesh {
    faces: Vec<Face>,
    normals: Vec<Option<[f64; 3]>>,
    links: Vec<[Edge; 3]>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    seed: u32,
    faces: Vec<u32>,
}
impl Selection {
    pub fn seed(&self) -> u32 {
        self.seed
    }
    /// Exact sorted original triangle ordinals, never renderer row numbers.
    pub fn faces(&self) -> &[u32] {
        &self.faces
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub selection: Selection,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    pub blocked: Blocked,
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn normal(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Result<Option<[f64; 3]>, Error> {
    let u = sub(b, a);
    let v = sub(c, a);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let len = cross[0].hypot(cross[1]).hypot(cross[2]);
    if !len.is_finite() {
        return Err(Error::InvalidGeometry);
    }
    Ok((len > 0.).then(|| cross.map(|x| x / len)))
}
impl RegionMesh {
    pub fn new(positions: &[[f64; 3]], faces: Vec<Face>) -> Result<Self, Error> {
        if positions.is_empty()
            || faces.is_empty()
            || positions.len() > MAX_POSITIONS
            || faces.len() > MAX_FACES
        {
            return Err(Error::ResourceLimit);
        }
        if positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::InvalidGeometry);
        }
        let mut normals = Vec::with_capacity(faces.len());
        let mut links = vec![[Edge::Boundary; 3]; faces.len()];
        let mut edges = BTreeMap::<(u32, u32), Vec<(usize, usize)>>::new();
        for (i, f) in faces.iter().enumerate() {
            if f.positions.iter().any(|&p| p as usize >= positions.len()) {
                return Err(Error::InvalidGeometry);
            }
            if f.membership.is_some_and(|x| !(0. ..=1.).contains(&x)) {
                return Err(Error::InvalidMembership);
            }
            let [a, b, c] = f.positions.map(|p| positions[p as usize]);
            let n = normal(a, b, c)?;
            normals.push(n);
            for (k, link) in links[i].iter_mut().enumerate() {
                let [a, b] = [f.positions[k], f.positions[(k + 1) % 3]];
                if a == b {
                    *link = Edge::Degenerate;
                    continue;
                }
                edges.entry((a.min(b), a.max(b))).or_default().push((i, k));
            }
        }
        // Never allow a degenerate incident face to make a source boundary
        // appear manifold. In particular no skipped face reveals false links.
        for members in edges.values() {
            if members.len() > 2 {
                for &(f, k) in members {
                    links[f][k] = Edge::Nonmanifold;
                }
            } else if members.len() == 2 {
                let [(a, k), (b, l)] = [members[0], members[1]];
                if a != b && normals[a].is_some() && normals[b].is_some() {
                    links[a][k] = Edge::Neighbor(b as u32);
                    links[b][l] = Edge::Neighbor(a as u32);
                } else {
                    links[a][k] = Edge::Degenerate;
                    links[b][l] = Edge::Degenerate;
                }
            } else {
                let (a, k) = members[0];
                if normals[a].is_none() {
                    links[a][k] = Edge::Degenerate;
                }
            }
        }
        Ok(Self {
            faces,
            normals,
            links,
        })
    }
    fn check(&self, id: u32) -> Result<(), Error> {
        let i = id as usize;
        if i >= self.faces.len() {
            return Err(Error::InvalidFace);
        }
        if self.normals[i].is_none() {
            return Err(Error::DegenerateFace);
        }
        Ok(())
    }
    /// Exact connectedness through shared nondegenerate manifold POSITION
    /// edges. A point contact, coincident but differently indexed seam, and
    /// nonmanifold edge do not qualify. Region contains the explicit seed.
    pub fn select(&self, seed: u32, ids: &[u32]) -> Result<Selection, Error> {
        if ids.is_empty() || ids.len() > MAX_FACES {
            return Err(Error::ResourceLimit);
        }
        self.check(seed)?;
        let mut selected = BTreeSet::new();
        for &id in ids {
            self.check(id)?;
            if !selected.insert(id) {
                return Err(Error::DuplicateFace);
            }
        }
        if !selected.contains(&seed) {
            return Err(Error::SeedRequired);
        }
        let mut seen = BTreeSet::from([seed]);
        let mut pending = VecDeque::from([seed]);
        while let Some(id) = pending.pop_front() {
            for edge in self.links[id as usize] {
                if let Edge::Neighbor(next) = edge {
                    if selected.contains(&next) && seen.insert(next) {
                        pending.push_back(next);
                    }
                }
            }
        }
        if seen.len() != selected.len() {
            return Err(Error::Disconnected);
        }
        Ok(Selection {
            seed,
            faces: selected.into_iter().collect(),
        })
    }
    fn policy(&self, selection: &Selection, policy: GrowthPolicy) -> Result<(), Error> {
        if policy.max_faces == 0
            || policy.max_faces > MAX_FACES
            || selection.faces.len() > policy.max_faces
            || policy
                .min_membership
                .is_some_and(|x| !(0. ..=1.).contains(&x))
            || policy
                .max_membership_delta
                .is_some_and(|x| !(0. ..=1.).contains(&x))
            || policy
                .max_normal_angle_degrees
                .is_some_and(|x| !(0. ..=180.).contains(&x))
        {
            return Err(Error::InvalidPolicy);
        }
        if (policy.min_membership.is_some() || policy.max_membership_delta.is_some())
            && self.faces.iter().any(|f| f.membership.is_none())
        {
            return Err(Error::InvalidMembership);
        }
        Ok(())
    }
    fn allowed(&self, a: u32, b: u32, policy: GrowthPolicy, blocked: &mut Blocked) -> bool {
        let a = a as usize;
        let b = b as usize;
        let x = &self.faces[a];
        let y = &self.faces[b];
        if policy.same_material && x.material != y.material {
            blocked.material += 1;
            return false;
        }
        if policy
            .min_membership
            .is_some_and(|m| y.membership.unwrap() < m)
        {
            blocked.membership += 1;
            return false;
        }
        if policy
            .max_membership_delta
            .is_some_and(|d| (x.membership.unwrap() - y.membership.unwrap()).abs() > d)
        {
            blocked.weight_delta += 1;
            return false;
        }
        if policy.max_normal_angle_degrees.is_some_and(|angle| {
            dot(self.normals[a].unwrap(), self.normals[b].unwrap()).clamp(-1., 1.)
                < angle.to_radians().cos()
        }) {
            blocked.normal_angle += 1;
            return false;
        }
        true
    }
    pub fn grow(
        &self,
        selection: &Selection,
        policy: GrowthPolicy,
        rings: usize,
    ) -> Result<Update, Error> {
        let original = self.select(selection.seed, &selection.faces)?;
        self.policy(&original, policy)?;
        if !(1..=MAX_RINGS).contains(&rings) {
            return Err(Error::InvalidPolicy);
        }
        let mut selected = original.faces.iter().copied().collect::<BTreeSet<_>>();
        let mut frontier = selected.clone();
        let mut blocked = Blocked::default();
        for _ in 0..rings {
            let mut candidates = BTreeSet::new();
            for a in frontier {
                for edge in self.links[a as usize] {
                    match edge {
                        Edge::Neighbor(b) if !selected.contains(&b) => {
                            if self.allowed(a, b, policy, &mut blocked) {
                                candidates.insert(b);
                            }
                        }
                        Edge::Boundary => blocked.open_edges += 1,
                        Edge::Nonmanifold => blocked.nonmanifold_edges += 1,
                        Edge::Degenerate => blocked.degenerate_edges += 1,
                        _ => {}
                    }
                }
            }
            if candidates.is_empty() {
                break;
            }
            if selected.len() + candidates.len() > policy.max_faces {
                return Err(Error::ResourceLimit);
            }
            selected.extend(candidates.iter().copied());
            frontier = candidates;
        }
        let faces = selected.into_iter().collect::<Vec<_>>();
        let added = faces
            .iter()
            .filter(|id| original.faces.binary_search(id).is_err())
            .copied()
            .collect();
        Ok(Update {
            selection: self.select(original.seed, &faces)?,
            added,
            removed: vec![],
            blocked,
        })
    }
    /// One explicitly pointed adjacent face may be added, subject to the same
    /// visible user growth policy. No disconnected additions.
    pub fn add_face(
        &self,
        selection: &Selection,
        id: u32,
        policy: GrowthPolicy,
    ) -> Result<Selection, Error> {
        let original = self.select(selection.seed, &selection.faces)?;
        self.check(id)?;
        self.policy(&original, policy)?;
        if original.faces.binary_search(&id).is_ok() {
            return Err(Error::DuplicateFace);
        }
        if original.faces.len() >= policy.max_faces {
            return Err(Error::ResourceLimit);
        }
        let mut adjacent = false;
        let mut blocked = Blocked::default();
        for &a in &original.faces {
            if self.links[a as usize].contains(&Edge::Neighbor(id)) {
                adjacent = true;
                if self.allowed(a, id, policy, &mut blocked) {
                    let mut selected = original.faces.clone();
                    selected.push(id);
                    return self.select(original.seed, &selected);
                }
            }
        }
        Err(if adjacent {
            Error::GrowthBoundary
        } else {
            Error::NotAdjacent
        })
    }
    /// Explicit remove, or boundary erosion. Never discard an unselected
    /// disconnected remainder automatically; refuse and let user review.
    pub fn remove_face(&self, selection: &Selection, id: u32) -> Result<Selection, Error> {
        let original = self.select(selection.seed, &selection.faces)?;
        if id == original.seed {
            return Err(Error::SeedRequired);
        }
        if original.faces.binary_search(&id).is_err() {
            return Err(Error::InvalidFace);
        }
        let selected = original
            .faces
            .into_iter()
            .filter(|&f| f != id)
            .collect::<Vec<_>>();
        self.select(original.seed, &selected)
    }
    pub fn shrink(&self, selection: &Selection, rings: usize) -> Result<Update, Error> {
        let original = self.select(selection.seed, &selection.faces)?;
        if !(1..=MAX_RINGS).contains(&rings) {
            return Err(Error::InvalidPolicy);
        }
        let mut selected = original.faces.iter().copied().collect::<BTreeSet<_>>();
        for _ in 0..rings {
            let removal = selected
                .iter()
                .filter(|&&id| {
                    id != original.seed
                        && self.links[id as usize].iter().any(|edge| match edge {
                            Edge::Neighbor(other) => !selected.contains(other),
                            _ => true,
                        })
                })
                .copied()
                .collect::<Vec<_>>();
            if removal.is_empty() {
                break;
            }
            for id in removal {
                selected.remove(&id);
            }
            self.select(original.seed, &selected.iter().copied().collect::<Vec<_>>())?;
        }
        let faces = selected.into_iter().collect::<Vec<_>>();
        let removed = original
            .faces
            .iter()
            .filter(|id| faces.binary_search(id).is_err())
            .copied()
            .collect();
        Ok(Update {
            selection: self.select(original.seed, &faces)?,
            added: vec![],
            removed,
            blocked: Blocked::default(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> GrowthPolicy {
        GrowthPolicy {
            same_material: true,
            min_membership: Some(0.5),
            max_membership_delta: Some(0.3),
            max_normal_angle_degrees: Some(45.),
            max_faces: 16,
        }
    }
    fn f(positions: [u32; 3], material: u32, membership: f64) -> Face {
        Face {
            positions,
            material: Some(material),
            membership: Some(membership),
        }
    }
    #[test]
    fn exact_source_edge_growth_and_shrink_preserve_seed() {
        let points = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [2., 0., 0.],
            [2., 1., 0.],
        ];
        let mesh = RegionMesh::new(
            &points,
            vec![
                f([0, 1, 2], 0, 0.8),
                f([1, 3, 2], 0, 0.8),
                f([1, 4, 3], 0, 0.8),
                f([4, 5, 3], 0, 0.8),
            ],
        )
        .unwrap();
        let s = mesh.select(0, &[0]).unwrap();
        let g = mesh.grow(&s, policy(), 2).unwrap();
        assert_eq!(g.selection.faces(), [0, 1, 2]);
        assert_eq!(g.added, [1, 2]);
        let all = mesh.add_face(&g.selection, 3, policy()).unwrap();
        assert_eq!(all.faces(), [0, 1, 2, 3]);
        assert_eq!(mesh.remove_face(&all, 1), Err(Error::Disconnected));
        let shrunk = mesh.shrink(&all, 1).unwrap();
        assert_eq!(shrunk.selection.faces(), [0]);
        assert_eq!(shrunk.removed, [1, 2, 3]);
        assert_eq!(s.faces(), [0]);
    }
    #[test]
    fn no_point_contact_weld_or_nonmanifold_crossing() {
        let points = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., -1., 0.],
            [0., 0., 1.],
            [0., 0., 0.],
            [1., 0., 0.],
            [-1., 0., 0.],
            [-1., 1., 0.],
        ];
        let mesh = RegionMesh::new(
            &points,
            vec![
                f([0, 1, 2], 0, 1.),
                f([1, 0, 3], 0, 1.),
                f([0, 1, 4], 0, 1.),
                f([5, 6, 3], 0, 1.),
                f([0, 7, 8], 0, 1.),
            ],
        )
        .unwrap();
        let s = mesh.select(0, &[0]).unwrap();
        let g = mesh.grow(&s, policy(), 4).unwrap();
        assert_eq!(g.selection.faces(), [0]);
        assert!(g.blocked.nonmanifold_edges > 0);
        assert_eq!(mesh.add_face(&s, 3, policy()), Err(Error::NotAdjacent));
        assert_eq!(mesh.select(0, &[0, 4]), Err(Error::Disconnected));
    }
    #[test]
    fn explicit_material_membership_angle_and_gradient_boundaries() {
        let points = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [0., 0., 1.],
            [-1., 0., 0.],
        ];
        let mesh = RegionMesh::new(
            &points,
            vec![
                f([0, 1, 2], 0, 0.8),
                f([1, 3, 2], 1, 0.99),
                f([1, 0, 4], 0, 0.8),
                f([0, 2, 5], 0, 0.1),
            ],
        )
        .unwrap();
        let s = mesh.select(0, &[0]).unwrap();
        let g = mesh.grow(&s, policy(), 1).unwrap();
        assert_eq!(g.selection.faces(), [0]);
        assert_eq!(
            (
                g.blocked.material,
                g.blocked.normal_angle,
                g.blocked.membership
            ),
            (1, 1, 1)
        );
        let mut pol = policy();
        pol.same_material = false;
        pol.max_membership_delta = Some(0.1);
        let g = mesh.grow(&s, pol, 1).unwrap();
        assert_eq!(g.blocked.weight_delta, 1);
        pol.max_membership_delta = None;
        let g = mesh.grow(&s, pol, 1).unwrap();
        assert_eq!(g.selection.faces(), [0, 1]);
    }
    #[test]
    fn bounded_growth_refuses_atomically_and_invalid_source() {
        let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]];
        let mesh =
            RegionMesh::new(&points, vec![f([0, 1, 2], 0, 0.8), f([1, 3, 2], 0, 0.8)]).unwrap();
        let s = mesh.select(0, &[0]).unwrap();
        let mut pol = policy();
        pol.max_faces = 1;
        assert_eq!(mesh.grow(&s, pol, 1), Err(Error::ResourceLimit));
        assert_eq!(s.faces(), [0]);
        assert_eq!(mesh.remove_face(&s, 0), Err(Error::SeedRequired));
        assert!(RegionMesh::new(&points, vec![f([0, 1, 9], 0, 1.)]).is_err());
    }
}
