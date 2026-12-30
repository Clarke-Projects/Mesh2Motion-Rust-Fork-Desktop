//! Opt-in source-index cloth patch and deterministic, bounded playback driver.
//! No welding, remeshing, skin edits, automatic anatomy, or export. Caller
//! must bind the primitive identity and verified attachment/collider transforms
//! to its immutable accepted asset/clip snapshot before creating a preview.
use crate::{
    mesh_build::{build_cloth, ClothOptions},
    simulation::{
        Collider, Config, NativeSimulation, PinConstraintFailure, ReviewedSubstep, SimulationError,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_SOURCE_VERTICES: usize = 1_000_000;
const MAX_SOURCE_FACES: usize = 2_000_000;
const MAX_PATCH_VERTICES: usize = 16_384;
const MAX_PATCH_FACES: usize = 32_768;
const MAX_FRAMES: usize = 3_600;
const MAX_DRIVER_ROWS: usize = 4_000_000;

#[derive(Debug)]
pub enum ReviewError {
    Inventory,
    InvalidSource,
    DuplicateSelection,
    MissingAttachment,
    UnpinnedCut,
    Disconnected,
    InvalidDriver,
    ExportNotSupported,
    Solver(SimulationError),
    PinConstraint {
        source_vertices: Vec<u32>,
        witness: Box<PinConstraintFailure>,
    },
    PoisonedPrivateState,
}
impl From<SimulationError> for ReviewError {
    fn from(e: SimulationError) -> Self {
        Self::Solver(e)
    }
}

/// The selected faces and attachments use exact indices in one ordinary
/// indexed primitive, not expanded renderer rows or proximity-welded IDs.
/// Source positions must already be in the actual frame-zero world space.
#[derive(Debug)]
pub struct ReviewedCloth {
    source_vertices: Vec<u32>,
    source_faces: Vec<u32>,
    source_to_simulation: Vec<u32>,
    groups: Vec<Vec<u32>>,
    positions: Vec<[f32; 3]>,
    faces: Vec<[u32; 3]>,
    pinned: Vec<bool>,
    material: ClothOptions,
}
impl ReviewedCloth {
    pub fn from_review(
        positions: &[[f32; 3]],
        faces: &[[u32; 3]],
        selected_faces: &[u32],
        attachment_vertices: &[u32],
        material: ClothOptions,
    ) -> Result<Self, ReviewError> {
        Self::from_reviewed_groups(
            positions,
            faces,
            selected_faces,
            attachment_vertices,
            &[],
            material,
        )
    }
    /// A reviewed group must contain exact coincident frame-zero source rows
    /// and must be confirmed by the host as one physical seam, not overlapping
    /// garments. All members remain separate source vertices for rendering.
    /// The caller must additionally verify compatible authored bind/skin data.
    pub fn from_reviewed_groups(
        positions: &[[f32; 3]],
        faces: &[[u32; 3]],
        selected_faces: &[u32],
        attachment_vertices: &[u32],
        reviewed_groups: &[Vec<u32>],
        material: ClothOptions,
    ) -> Result<Self, ReviewError> {
        if positions.is_empty()
            || positions.len() > MAX_SOURCE_VERTICES
            || faces.is_empty()
            || faces.len() > MAX_SOURCE_FACES
            || selected_faces.is_empty()
            || selected_faces.len() > MAX_PATCH_FACES
            || attachment_vertices.is_empty()
            || attachment_vertices.len() > MAX_PATCH_VERTICES
        {
            return Err(ReviewError::Inventory);
        }
        if positions
            .iter()
            .flatten()
            .any(|x| !x.is_finite() || x.abs() > 100_000.)
            || faces.iter().any(|f| {
                f.iter().any(|&v| v as usize >= positions.len())
                    || f[0] == f[1]
                    || f[1] == f[2]
                    || f[0] == f[2]
            })
        {
            return Err(ReviewError::InvalidSource);
        }
        let selected = selected_faces.iter().copied().collect::<BTreeSet<_>>();
        let pins = attachment_vertices.iter().copied().collect::<BTreeSet<_>>();
        if selected.len() != selected_faces.len() || pins.len() != attachment_vertices.len() {
            return Err(ReviewError::DuplicateSelection);
        }
        if selected.iter().any(|&i| i as usize >= faces.len()) {
            return Err(ReviewError::InvalidSource);
        }
        let vertices = selected
            .iter()
            .flat_map(|&i| faces[i as usize])
            .collect::<BTreeSet<_>>();
        if vertices.len() > MAX_PATCH_VERTICES {
            return Err(ReviewError::Inventory);
        }
        if !pins.is_subset(&vertices) || pins.len() == vertices.len() {
            return Err(ReviewError::MissingAttachment);
        }
        let mut group_rows = BTreeMap::<u32, u32>::new();
        if reviewed_groups.len() > MAX_PATCH_VERTICES {
            return Err(ReviewError::Inventory);
        }
        for group in reviewed_groups {
            if group.len() < 2 || group.len() > MAX_PATCH_VERTICES {
                return Err(ReviewError::InvalidSource);
            }
            let leader = *group.iter().min().ok_or(ReviewError::InvalidSource)?;
            if !vertices.contains(&leader) {
                return Err(ReviewError::InvalidSource);
            }
            for &v in group {
                if !vertices.contains(&v)
                    || positions[v as usize] != positions[leader as usize]
                    || pins.contains(&v) != pins.contains(&leader)
                    || group_rows.insert(v, leader).is_some()
                {
                    return Err(ReviewError::InvalidSource);
                }
            }
        }
        let leader = |v: u32| group_rows.get(&v).copied().unwrap_or(v);
        let position_key =
            |v: u32| positions[v as usize].map(|x| if x == 0. { 0 } else { x.to_bits() });
        // If a free selected vertex has an exact coincident unselected row,
        // or an unreviewed coincident free row, refuse rather than guessing
        // that two UV seams / layers should be attached or torn apart.
        let mut free_locations = BTreeMap::new();
        for &v in &vertices {
            if !pins.contains(&v)
                && free_locations
                    .insert(position_key(v), leader(v))
                    .is_some_and(|old| old != leader(v))
            {
                return Err(ReviewError::InvalidSource);
            }
        }
        for (i, f) in faces.iter().enumerate() {
            if !selected.contains(&(i as u32))
                && f.iter()
                    .any(|&v| free_locations.contains_key(&position_key(v)))
            {
                return Err(ReviewError::UnpinnedCut);
            }
        }
        // Require edge-connected selection after explicit private grouping.
        let mut edges = BTreeMap::<[u32; 2], Vec<u32>>::new();
        for &i in &selected {
            let [a, b, c] = faces[i as usize].map(leader);
            if a == b || b == c || a == c {
                return Err(ReviewError::InvalidSource);
            }
            for (u, v) in [(a, b), (b, c), (c, a)] {
                edges.entry([u.min(v), u.max(v)]).or_default().push(i);
            }
        }
        if edges.values().any(|v| v.len() > 2) {
            return Err(ReviewError::InvalidSource);
        }
        let mut seen = BTreeSet::new();
        let mut stack = vec![*selected.first().ok_or(ReviewError::Inventory)?];
        while let Some(i) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            let [a, b, c] = faces[i as usize].map(leader);
            for (u, v) in [(a, b), (b, c), (c, a)] {
                stack.extend(
                    edges[&[u.min(v), u.max(v)]]
                        .iter()
                        .copied()
                        .filter(|j| !seen.contains(j)),
                );
            }
        }
        if seen != selected {
            return Err(ReviewError::Disconnected);
        }
        let source_vertices = vertices.into_iter().collect::<Vec<_>>();
        let source_faces = selected.into_iter().collect::<Vec<_>>();
        let mut groups = BTreeMap::<u32, Vec<u32>>::new();
        for &v in &source_vertices {
            groups.entry(leader(v)).or_default().push(v);
        }
        let remap = groups
            .keys()
            .enumerate()
            .map(|(i, &v)| (v, i as u32))
            .collect::<BTreeMap<_, _>>();
        let source_to_simulation = source_vertices
            .iter()
            .map(|&v| remap[&leader(v)])
            .collect::<Vec<_>>();
        let patch_faces = source_faces
            .iter()
            .map(|&i| faces[i as usize].map(|v| remap[&leader(v)]))
            .collect::<Vec<_>>();
        let patch_positions = groups
            .keys()
            .map(|&v| positions[v as usize])
            .collect::<Vec<_>>();
        let pinned = groups.keys().map(|v| pins.contains(v)).collect::<Vec<_>>();
        let groups = groups.into_values().collect::<Vec<_>>();
        // Existing qualified admission owns degeneracy, rest quantities,
        // connectivity, mass and material validation. No duplicate solver.
        build_cloth(&patch_positions, &patch_faces, &pinned, material)
            .map_err(|e| ReviewError::Solver(SimulationError::Mesh(e)))?;
        Ok(Self {
            source_vertices,
            source_faces,
            source_to_simulation,
            groups,
            positions: patch_positions,
            faces: patch_faces,
            pinned,
            material,
        })
    }
    pub fn source_vertices(&self) -> &[u32] {
        &self.source_vertices
    }
    pub fn simulation_rest_positions(&self) -> &[[f32; 3]] {
        &self.positions
    }
    pub fn simulation_faces(&self) -> &[[u32; 3]] {
        &self.faces
    }
    pub fn source_faces(&self) -> &[u32] {
        &self.source_faces
    }
    /// One solver row per source vertex, same order as source_vertices.
    pub fn source_to_simulation(&self) -> &[u32] {
        &self.source_to_simulation
    }
    pub fn pinned_source_groups(&self) -> impl Iterator<Item = &[u32]> + '_ {
        self.groups
            .iter()
            .zip(&self.pinned)
            .filter_map(|(g, &p)| p.then_some(g.as_slice()))
    }
    pub fn pinned_source_vertices(&self) -> impl Iterator<Item = u32> + '_ {
        self.pinned_source_groups().flat_map(|g| g.iter().copied())
    }
    pub fn export(&self) -> Result<(), ReviewError> {
        Err(ReviewError::ExportNotSupported)
    }
}

/// Immutable per-tick inputs sampled from one exact accepted animation.
/// Attachment world positions follow pinned_source_vertices() order. Body
/// collision proxies are user-reviewed and supplied at every tick, never
/// inferred from bone names or from a fixed rest-pose bounding box.
#[derive(Clone, Debug)]
pub struct DriverFrame {
    pub attachments: Vec<[f32; 3]>,
    pub capsules: Vec<Collider>,
}

pub struct ReviewedPlayback {
    patch: ReviewedCloth,
    solver: NativeSimulation,
    drivers: Vec<DriverFrame>,
    frame_dt: f32,
    strict_substeps: Option<Vec<Vec<ReviewedSubstep>>>,
    poisoned: bool,
}
impl ReviewedPlayback {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        patch: ReviewedCloth,
        config: Config,
        drivers: Vec<DriverFrame>,
    ) -> Result<Self, ReviewError> {
        let pins = patch.pinned_source_vertices().count();
        let n = drivers.len();
        let caps = config.capsules.len();
        if n == 0
            || n > MAX_FRAMES
            || caps == 0
            || caps > 32
            || n.checked_mul(pins + caps)
                .is_none_or(|x| x > MAX_DRIVER_ROWS)
            || !config.frame_dt.is_finite()
            || config.frame_dt <= 0.
        {
            return Err(ReviewError::InvalidDriver);
        }
        let valid = |x: &f32| x.is_finite() && x.abs() <= 100_000.;
        if drivers.iter().any(|d| {
            d.attachments.len() != pins
                || d.capsules.len() != caps
                || !d.attachments.iter().flatten().all(valid)
                || d.capsules.iter().any(|c| {
                    c.radius <= 0.
                        || !std::iter::once(&c.radius)
                            .chain(&c.start)
                            .chain(&c.end)
                            .chain(&c.velocity)
                            .all(valid)
                })
        }) {
            return Err(ReviewError::InvalidDriver);
        }
        for d in &drivers {
            let mut at = 0;
            for g in patch.pinned_source_groups() {
                let a = d.attachments[at];
                if d.attachments[at..at + g.len()].iter().any(|p| *p != a) {
                    return Err(ReviewError::InvalidDriver);
                }
                at += g.len();
            }
        }
        let dt = config.frame_dt;
        let solver = NativeSimulation::from_cloth(
            device,
            queue,
            &patch.positions,
            &patch.faces,
            &patch.pinned,
            patch.material,
            config,
        )?;
        Ok(Self {
            patch,
            solver,
            drivers,
            frame_dt: dt,
            strict_substeps: None,
            poisoned: false,
        })
    }
    /// Separate qualified private route: actual animation substeps rather
    /// than applying the final frame target early in every solver substep.
    /// A refused substep is never published and poisons the private candidate
    /// until explicit reset; no post-hoc pin write or altered solver tolerance.
    pub fn new_strict(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        patch: ReviewedCloth,
        config: Config,
        drivers: Vec<DriverFrame>,
        substeps: Vec<Vec<DriverFrame>>,
    ) -> Result<Self, ReviewError> {
        let count = config.substeps as usize;
        if count == 0
            || count > 16
            || substeps.len() != drivers.len()
            || substeps
                .len()
                .checked_mul(count)
                .and_then(|n| n.checked_mul(patch.positions.len()))
                .is_none_or(|n| n > MAX_DRIVER_ROWS)
            || substeps.iter().any(|f| f.len() != count)
        {
            return Err(ReviewError::InvalidDriver);
        }
        let pins = patch.pinned_source_vertices().count();
        let capsules = config.capsules.len();
        let mut strict = Vec::with_capacity(substeps.len());
        for (frame, final_driver) in substeps.into_iter().zip(&drivers) {
            let last = frame.last().ok_or(ReviewError::InvalidDriver)?;
            if last.attachments != final_driver.attachments
                || last.capsules.len() != final_driver.capsules.len()
                || last
                    .capsules
                    .iter()
                    .zip(&final_driver.capsules)
                    .any(|(a, b)| a.start != b.start || a.end != b.end || a.radius != b.radius)
            {
                return Err(ReviewError::InvalidDriver);
            }
            let mut rows = Vec::with_capacity(count);
            for sub in frame {
                if sub.attachments.len() != pins || sub.capsules.len() != capsules {
                    return Err(ReviewError::InvalidDriver);
                }
                let mut at = 0;
                let mut targets = Vec::with_capacity(patch.positions.len());
                for (&p, g) in patch.pinned.iter().zip(&patch.groups) {
                    if !p {
                        targets.push([0.; 4]);
                        continue;
                    }
                    let a = sub.attachments[at];
                    if a.iter().any(|x| !x.is_finite() || x.abs() > 100_000.)
                        || sub.attachments[at..at + g.len()].iter().any(|b| *b != a)
                    {
                        return Err(ReviewError::InvalidDriver);
                    }
                    at += g.len();
                    targets.push([a[0], a[1], a[2], 1.]);
                }
                rows.push(ReviewedSubstep {
                    pin_targets: targets,
                    capsules: sub.capsules,
                });
            }
            strict.push(rows);
        }
        let mut result = Self::new(device, queue, patch, config, drivers)?;
        result.strict_substeps = Some(strict);
        Ok(result)
    }
    /// A target frame means an exact fixed tick. Backward seek replays from
    /// rest using the same immutable drivers, independent of GUI cadence.
    /// No looping or overshoot, and no new driver sampling during replay.
    pub fn seek(&mut self, frame: u32) -> Result<(), ReviewError> {
        if self.poisoned {
            return Err(ReviewError::PoisonedPrivateState);
        }
        if frame as usize > self.drivers.len() {
            return Err(ReviewError::InvalidDriver);
        }
        if frame < self.solver.frame() {
            self.solver.reset()?;
        }
        while self.solver.frame() < frame {
            if let Some(substeps) = &self.strict_substeps {
                let index = self.solver.frame() as usize;
                if let Err(e) = self.solver.advance_reviewed(&substeps[index]) {
                    self.poisoned = true;
                    return Err(match e {
                        SimulationError::PinConstraint(witness) => {
                            let source_vertices = self
                                .patch
                                .groups
                                .get(witness.simulation_vertex)
                                .cloned()
                                .ok_or(ReviewError::InvalidDriver)?;
                            ReviewError::PinConstraint {
                                source_vertices,
                                witness,
                            }
                        }
                        e => ReviewError::Solver(e),
                    });
                }
                continue;
            }
            let d = &self.drivers[self.solver.frame() as usize];
            let mut at = 0;
            let targets = self
                .patch
                .pinned
                .iter()
                .zip(&self.patch.groups)
                .map(|(&p, g)| {
                    if p {
                        let a = d.attachments[at];
                        at += g.len();
                        [a[0], a[1], a[2], 1.]
                    } else {
                        [0.; 4]
                    }
                })
                .collect::<Vec<_>>();
            self.solver.advance(Some(&targets), Some(&d.capsules))?;
        }
        Ok(())
    }
    pub fn reset(&mut self) -> Result<(), ReviewError> {
        self.solver.reset()?;
        self.poisoned = false;
        Ok(())
    }
    pub fn frame(&self) -> u32 {
        self.solver.frame()
    }
    pub fn frame_dt(&self) -> f32 {
        self.frame_dt
    }
    pub fn positions(&self) -> &wgpu::Buffer {
        self.solver.positions()
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    pub fn patch(&self) -> &ReviewedCloth {
        &self.patch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_index_attachment_closes_cut_and_preserves_order() {
        let p = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [2., 1., 0.],
        ];
        let f = [[0, 1, 2], [1, 3, 2], [1, 4, 3]];
        assert!(matches!(
            ReviewedCloth::from_review(&p, &f, &[1, 0], &[1], ClothOptions::default()),
            Err(ReviewError::UnpinnedCut)
        ));
        let patch =
            ReviewedCloth::from_review(&p, &f, &[1, 0], &[3, 1], ClothOptions::default()).unwrap();
        assert_eq!(patch.source_faces(), &[0, 1]);
        assert_eq!(patch.source_vertices(), &[0, 1, 2, 3]);
        assert_eq!(
            patch.pinned_source_vertices().collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert!(matches!(
            patch.export(),
            Err(ReviewError::ExportNotSupported)
        ));
        assert!(matches!(
            ReviewedCloth::from_review(&p, &f, &[0, 0], &[1], ClothOptions::default()),
            Err(ReviewError::DuplicateSelection)
        ));
    }
    #[test]
    fn explicit_uv_groups_keep_source_scatter_and_refuse_unreviewed_seam() {
        let p = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
        ];
        let f = [[0, 1, 2], [3, 4, 5]];
        let material = ClothOptions::default();
        assert!(ReviewedCloth::from_review(&p, &f, &[0, 1], &[0], material).is_err());
        let patch = ReviewedCloth::from_reviewed_groups(
            &p,
            &f,
            &[0, 1],
            &[0],
            &[vec![1, 3], vec![2, 5]],
            material,
        )
        .unwrap();
        assert_eq!(patch.source_vertices(), &[0, 1, 2, 3, 4, 5]);
        assert_eq!(patch.source_to_simulation(), &[0, 1, 2, 1, 3, 2]);
        assert!(ReviewedCloth::from_reviewed_groups(
            &p,
            &f,
            &[0, 1],
            &[0, 1],
            &[vec![1, 3], vec![2, 5]],
            material
        )
        .is_err());
    }
    #[test]
    fn disconnected_point_attachment_refused() {
        let p = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [-1., 0., 0.],
            [0., -1., 0.],
        ];
        let f = [[0, 1, 2], [0, 3, 4]];
        assert!(matches!(
            ReviewedCloth::from_review(&p, &f, &[0, 1], &[0], ClothOptions::default()),
            Err(ReviewError::Disconnected)
        ));
    }
}
