//! Private, opt-in cloth surface candidate from an exact native retarget bake.
//! Uses the existing verified canonical/native surface evaluator and qualified
//! deform-physics solver. No new skeleton tracks, primary gait edits, source
//! writes, automatic selection, renderer switch, or export authority.
use super::{
    full_geometry_plan, norm, scope_identity, sub, Geometry, PoseFrameScope, PoseProposalError,
};
use crate::{
    retarget::{NativeRetarget, RetargetBake},
    retarget_seam_metrics::palette_holder,
    retarget_seam_review::SeamScope,
};
use m2m_deform_physics::{
    mesh_build::ClothOptions,
    reviewed_cloth::{DriverFrame, ReviewError, ReviewedCloth, ReviewedPlayback},
    simulation::{Collider, Config},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_TICKS: usize = 1800;
const MAX_SAMPLE_ROWS: usize = 2_000_000;
const MAX_REVIEWED_POINTS: usize = 16_384;
const PIN_TOL_M: f64 = 1e-5;
const MAX_COLLISION_TOL_M: f64 = 0.005;

#[derive(Debug)]
pub enum ClothCandidateError {
    Pose(PoseProposalError),
    Solver(ReviewError),
    InvalidSelection,
    Stale,
    Budget,
    Readback,
    PinDrift {
        source_vertex: u32,
        simulation_vertex: u32,
        expected: [f32; 3],
        actual: [f32; 3],
        error_m: f64,
    },
    ColliderPenetration,
    ExportUnsupported,
}
impl From<PoseProposalError> for ClothCandidateError {
    fn from(e: PoseProposalError) -> Self {
        Self::Pose(e)
    }
}
impl From<ReviewError> for ClothCandidateError {
    fn from(e: ReviewError) -> Self {
        Self::Solver(e)
    }
}

/// Radius is explicitly reviewed in canonical WORLD metres; endpoints are
/// bone-local positions, animated by actual validated FK. A zero-length
/// capsule is a sphere. Names are never used to infer body anatomy.
#[derive(Clone, Debug)]
pub struct BodyCapsule {
    pub start_bone_id: String,
    pub start_local: [f64; 3],
    pub end_bone_id: String,
    pub end_local: [f64; 3],
    pub radius_m: f32,
}
#[derive(Clone, Debug)]
pub struct ClothSelection {
    pub source: SeamScope,
    pub selected_faces: Vec<u32>,
    pub attachment_positions: Vec<u32>,
    pub reviewed_coincident_groups: Vec<Vec<u32>>,
    /// Explicit anatomy/geometry review by caller, not an automatic assertion.
    pub independently_confirmed: bool,
    pub colliders: Vec<BodyCapsule>,
    pub held_out_positions: Vec<u32>,
    /// Maximum allowed proxy penetration, world metres; not true body contact.
    pub collision_tolerance_m: f64,
    pub material: ClothOptions,
}
#[derive(Clone, Debug)]
pub struct ClothReview {
    scope: PoseFrameScope,
    selection: ClothSelection,
}
impl ClothReview {
    pub fn scope(&self) -> &PoseFrameScope {
        &self.scope
    }
}

/// Immutable sparse, world-space source-position override. Must be applied
/// AFTER skinning by a source-index-aware renderer. All absent rows—including
/// pins, feet, pelvis, body, and other primitives—stay on the accepted bake.
/// Normals/tangents must be reconstructed at affected triangles in a separately
/// qualified renderer consumer. No flat normal substitution or material copy.
#[derive(Debug)]
pub struct CornerOverride {
    pub source_corner: u32,
    pub source_position: u32,
    pub native_vertex: u32,
    pub world_position: [f32; 3],
}
#[derive(Debug)]
pub struct SurfaceCandidate {
    pub scope: PoseFrameScope,
    pub tick: u32,
    pub time_seconds: f64,
    pub source_positions_world: Vec<(u32, [f32; 3])>,
    pub affected_source_faces: Vec<u32>,
    pub corner_overrides: Vec<CornerOverride>,
    pub held_out_native_positions_world: Vec<(u32, [f32; 3])>,
    pub max_pin_error_m: f64,
    pub max_proxy_penetration_m: f64,
    pub min_edge_ratio_to_initial: f64,
    pub max_edge_ratio_to_initial: f64,
    pub p95_edge_ratio_to_initial: f64,
}

fn narrow(p: [f64; 3]) -> Result<[f32; 3], ClothCandidateError> {
    if p.iter().any(|x| !x.is_finite() || x.abs() > 100_000.) {
        return Err(ClothCandidateError::InvalidSelection);
    }
    Ok(p.map(|x| x as f32))
}
fn selected_vertices(
    g: &Geometry<'_>,
    selection: &ClothSelection,
) -> Result<BTreeSet<u32>, ClothCandidateError> {
    if !selection.independently_confirmed
        || selection.selected_faces.is_empty()
        || selection.selected_faces.len() > 32_768
        || selection.colliders.is_empty()
        || selection.colliders.len() > 32
        || selection.held_out_positions.is_empty()
        || selection.held_out_positions.len() > MAX_REVIEWED_POINTS
        || !selection.collision_tolerance_m.is_finite()
        || !(0. ..=MAX_COLLISION_TOL_M).contains(&selection.collision_tolerance_m)
    {
        return Err(ClothCandidateError::InvalidSelection);
    }
    let mut selected = BTreeSet::new();
    for &face in &selection.selected_faces {
        let f = g
            .primitive
            .triangles
            .get(face as usize)
            .ok_or(ClothCandidateError::InvalidSelection)?;
        for &c in f {
            selected.insert(
                *g.primitive
                    .corner_to_position
                    .get(c as usize)
                    .ok_or(ClothCandidateError::InvalidSelection)?,
            );
        }
    }
    if selected.len() > MAX_REVIEWED_POINTS {
        return Err(ClothCandidateError::Budget);
    }
    let pins = selection
        .attachment_positions
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if pins.is_empty()
        || pins.len() != selection.attachment_positions.len()
        || !pins.is_subset(&selected)
        || pins == selected
    {
        return Err(ClothCandidateError::InvalidSelection);
    }
    let held = selection
        .held_out_positions
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if held.len() != selection.held_out_positions.len()
        || held.iter().any(|&v| {
            v as usize >= g.raw_points.len() || selected.contains(&v) && !pins.contains(&v)
        })
    {
        return Err(ClothCandidateError::InvalidSelection);
    }
    // This first route refuses multiple primitives/instances which could hide
    // coincident seam twins outside the chosen authority. No automatic split.
    let s = g.scene.scene();
    let mesh = &s.meshes[selection.source.mesh];
    if mesh.primitives.len() != 1
        || s.nodes
            .iter()
            .filter(|n| {
                n.instance
                    .as_ref()
                    .is_some_and(|i| i.mesh.index() == selection.source.mesh)
            })
            .count()
            != 1
        || s.nodes.iter().filter(|n| n.instance.is_some()).count() != 1
    {
        return Err(ClothCandidateError::InvalidSelection);
    }
    // Explicit UV grouping also requires equal original canonical bind points
    // and exact authored sparse influence rows, not just frame-zero coincidence.
    let mut grouped = BTreeSet::new();
    for group in &selection.reviewed_coincident_groups {
        let first = *group.first().ok_or(ClothCandidateError::InvalidSelection)? as usize;
        if first >= g.raw_points.len() || group.len() < 2 {
            return Err(ClothCandidateError::InvalidSelection);
        }
        for &v in group {
            let i = v as usize;
            if !selected.contains(&v)
                || !grouped.insert(v)
                || g.raw_points[i] != g.raw_points[first]
                || g.weights.rows[i].len() != g.weights.rows[first].len()
                || g.weights.rows[i]
                    .iter()
                    .zip(&g.weights.rows[first])
                    .any(|(a, b)| {
                        a.joint_slot != b.joint_slot || a.weight.to_bits() != b.weight.to_bits()
                    })
            {
                return Err(ClothCandidateError::InvalidSelection);
            }
        }
    }
    // Current admitted one-primitive native GLB parser preserves accessor
    // row order (gltf.rs parse_primitive, then merged indices base zero).
    // Prove actual row and index identity, not merely equal vertex counts.
    let target = &g.owner.target;
    if target.vertices.len() != g.raw_points.len()
        || target.primitive_count != 1
        || target.mesh_count != 1
        || target.indices.iter().copied().ne(g
            .primitive
            .triangles
            .iter()
            .flatten()
            .map(|&c| g.primitive.corner_to_position[c as usize]))
        || target
            .vertices
            .iter()
            .zip(&g.raw_points)
            .any(|(v, p)| v.position.map(f64::from) != *p)
    {
        return Err(ClothCandidateError::InvalidSelection);
    }
    for (v, w) in target.vertices.iter().zip(&g.weights.rows) {
        let actual = v
            .joints
            .iter()
            .zip(&v.weights)
            .filter(|(_, w)| **w > 0.)
            .map(|(&j, &w)| (u32::from(j), w.to_bits()));
        if actual.ne(w
            .iter()
            .filter(|x| x.weight > 0.)
            .map(|x| (x.joint_slot, (x.weight as f32).to_bits())))
        {
            return Err(ClothCandidateError::InvalidSelection);
        }
    }
    Ok(selected)
}
fn collider_nodes(
    owner: &NativeRetarget,
    caps: &[BodyCapsule],
) -> Result<Vec<[usize; 2]>, ClothCandidateError> {
    caps.iter()
        .map(|c| {
            if c.radius_m <= 0.
                || !c.radius_m.is_finite()
                || c.radius_m > 100.
                || c.start_local
                    .iter()
                    .chain(&c.end_local)
                    .any(|x| !x.is_finite() || x.abs() > 100.)
            {
                return Err(ClothCandidateError::InvalidSelection);
            }
            let node = |id: &str| {
                owner
                    .trusted
                    .bones
                    .iter()
                    .position(|b| b.id == id)
                    .and_then(|i| owner.target.joint_nodes.get(i))
                    .copied()
                    .ok_or(ClothCandidateError::InvalidSelection)
            };
            Ok([node(&c.start_bone_id)?, node(&c.end_bone_id)?])
        })
        .collect()
}
fn capsules(
    world: &[m2m_scene::Affine64],
    specs: &[BodyCapsule],
    nodes: &[[usize; 2]],
    prior: Option<(&[Collider], f32)>,
) -> Result<Vec<Collider>, ClothCandidateError> {
    specs
        .iter()
        .zip(nodes)
        .enumerate()
        .map(|(i, (c, [a, b]))| {
            let start = narrow(
                world
                    .get(*a)
                    .ok_or(ClothCandidateError::InvalidSelection)?
                    .transform_point(c.start_local),
            )?;
            let end = narrow(
                world
                    .get(*b)
                    .ok_or(ClothCandidateError::InvalidSelection)?
                    .transform_point(c.end_local),
            )?;
            // Existing solver capsule velocity is a single translation vector. A
            // rotating capsule has endpoint velocities too; center velocity is
            // the reviewed approximation, shape endpoints still exact each tick.
            let velocity = prior.map_or([0.; 3], |(old, dt)| {
                std::array::from_fn(|k| {
                    ((start[k] - old[i].start[k]) + (end[k] - old[i].end[k])) / (2. * dt)
                })
            });
            if velocity.iter().any(|v| !v.is_finite()) {
                return Err(ClothCandidateError::InvalidSelection);
            }
            Ok(Collider {
                start,
                end,
                radius: c.radius_m,
                velocity,
            })
        })
        .collect()
}
fn capsule_depth(p: [f32; 3], c: &Collider) -> f64 {
    let a = c.start.map(f64::from);
    let b = c.end.map(f64::from);
    let d = sub(b, a);
    let v = sub(p.map(f64::from), a);
    let dot = |x: [f64; 3], y: [f64; 3]| x.iter().zip(y).map(|(x, y)| x * y).sum::<f64>();
    let length2 = dot(d, d);
    let t = if length2 > 0. {
        (dot(v, d) / length2).clamp(0., 1.)
    } else {
        0.
    };
    (f64::from(c.radius) - norm(std::array::from_fn(|k| v[k] - d[k] * t))).max(0.)
}

pub fn review(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    selection: ClothSelection,
) -> Result<ClothReview, ClothCandidateError> {
    let g = Geometry::open(owner, &selection.source)?;
    selected_vertices(&g, &selection)?;
    collider_nodes(owner, &selection.colliders)?;
    let scope = scope_identity(
        owner,
        bake,
        &selection.source,
        0.,
        &bake.sample(0.).map_err(|_| ClothCandidateError::Stale)?,
    )?;
    Ok(ClothReview { scope, selection })
}

/// Opaque candidate for the existing native viewport worker. Constructed
/// only after actual accepted bake identity and private solver readback.
/// No standalone arbitrary pose or world-row submission.
#[derive(Debug)]
pub struct PrivateClothViewportFrame {
    pub(crate) prepared: crate::viewport::NativeRig,
    pub(crate) time: f32,
    pub(crate) rows: Vec<m2m_document::EvaluatedValue>,
    pub(crate) input: mesh2motion_rust_fork_desktop_wgpu_renderer::ClothSurfaceInput,
}
pub struct PrivateClothPreview {
    review: ClothReview,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    playback: ReviewedPlayback,
    frames: Vec<DriverFrame>,
    time_seconds: Vec<f64>,
    pinned: BTreeSet<u32>,
    held_out: Vec<Vec<(u32, [f32; 3])>>,
}
impl PrivateClothPreview {
    /// Revalidate exact source/bake/mapping/policy and sample actual accepted
    /// gait at a bounded fixed timestep. Frame 0 is the animated start pose,
    /// not a rest-pose snap. Last frame is exact duration; fixed f32 dt has
    /// only representational rounding. All solver and renderer data is private.
    pub fn prepare(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        owner: &NativeRetarget,
        bake: &RetargetBake,
        review: &ClothReview,
        mut config: Config,
    ) -> Result<Self, ClothCandidateError> {
        let s = &review.selection;
        let zero = bake.sample(0.).map_err(|_| ClothCandidateError::Stale)?;
        if scope_identity(owner, bake, &s.source, 0., &zero)? != review.scope {
            return Err(ClothCandidateError::Stale);
        }
        let g = Geometry::open(owner, &s.source)?;
        let selected = selected_vertices(&g, s)?;
        let nodes = collider_nodes(owner, &s.colliders)?;
        let duration = bake.clip.duration_seconds;
        if !duration.is_finite()
            || duration <= 0.
            || !config.frame_dt.is_finite()
            || config.frame_dt < 1e-4
            || config.frame_dt > 0.2
        {
            return Err(ClothCandidateError::InvalidSelection);
        }
        let count = (duration / f64::from(config.frame_dt)).ceil();
        if count > MAX_TICKS as f64 {
            return Err(ClothCandidateError::Budget);
        }
        let n = count as usize;
        let time_seconds = (0..=n)
            .map(|i| duration * i as f64 / n as f64)
            .collect::<Vec<_>>();
        config.frame_dt = (duration / n as f64) as f32;
        let mut holder = palette_holder(&owner.target);
        let all = full_geometry_plan(&g)?;
        let f0 = g.evaluate(&mut holder, &all, &zero)?;
        let position_rows = (0..g.raw_points.len())
            .map(|i| narrow(f0.native[&i]))
            .collect::<Result<Vec<_>, _>>()?;
        let source_faces = g
            .primitive
            .triangles
            .iter()
            .map(|f| f.map(|c| g.primitive.corner_to_position[c as usize]))
            .collect::<Vec<_>>();
        let patch = ReviewedCloth::from_reviewed_groups(
            &position_rows,
            &source_faces,
            &s.selected_faces,
            &s.attachment_positions,
            &s.reviewed_coincident_groups,
            s.material,
        )?;
        let pinned = patch.pinned_source_vertices().collect::<BTreeSet<_>>();
        if patch
            .source_vertices()
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            != selected
        {
            return Err(ClothCandidateError::InvalidSelection);
        }
        let mut plan = all;
        plan.required_points = pinned
            .iter()
            .chain(&s.held_out_positions)
            .map(|&v| v as usize)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if n.checked_mul(plan.required_points.len() + nodes.len() * 2)
            .is_none_or(|x| x > MAX_SAMPLE_ROWS)
        {
            return Err(ClothCandidateError::Budget);
        }
        config.capsules = capsules(&f0.world, &s.colliders, &nodes, None)?;
        let mut frames = Vec::<DriverFrame>::with_capacity(n + 1);
        let mut held_out = Vec::with_capacity(n + 1);
        for (i, &time) in time_seconds.iter().enumerate() {
            let frame = if i == 0 {
                g.evaluate(&mut holder, &plan, &zero)?
            } else {
                g.evaluate(
                    &mut holder,
                    &plan,
                    &bake.sample(time).map_err(|_| ClothCandidateError::Stale)?,
                )?
            };
            let caps = capsules(
                &frame.world,
                &s.colliders,
                &nodes,
                frames
                    .last()
                    .map(|f| (f.capsules.as_slice(), config.frame_dt)),
            )?;
            let attachments = patch
                .pinned_source_vertices()
                .map(|v| narrow(frame.native[&(v as usize)]))
                .collect::<Result<Vec<_>, _>>()?;
            held_out.push(
                s.held_out_positions
                    .iter()
                    .map(|&v| Ok((v, narrow(frame.native[&(v as usize)])?)))
                    .collect::<Result<Vec<_>, ClothCandidateError>>()?,
            );
            frames.push(DriverFrame {
                attachments,
                capsules: caps,
            });
        }
        let count = config.substeps as usize;
        if count == 0 || count > 16 {
            return Err(ClothCandidateError::InvalidSelection);
        }
        let mut subplan = plan.clone();
        subplan.required_points = pinned.iter().map(|&v| v as usize).collect();
        if n.checked_mul(count)
            .and_then(|x| x.checked_mul(subplan.required_points.len() + nodes.len() * 2))
            .is_none_or(|x| x > MAX_SAMPLE_ROWS)
        {
            return Err(ClothCandidateError::Budget);
        }
        let mut subframes = Vec::with_capacity(n);
        let mut previous_caps = frames[0].capsules.clone();
        for i in 0..n {
            let mut frame = Vec::with_capacity(count);
            for k in 1..=count {
                let t = if k == count {
                    time_seconds[i + 1]
                } else {
                    time_seconds[i]
                        + (time_seconds[i + 1] - time_seconds[i]) * k as f64 / count as f64
                };
                let f = g.evaluate(
                    &mut holder,
                    &subplan,
                    &bake.sample(t).map_err(|_| ClothCandidateError::Stale)?,
                )?;
                let caps = capsules(
                    &f.world,
                    &s.colliders,
                    &nodes,
                    Some((&previous_caps, config.frame_dt / count as f32)),
                )?;
                let attachments = patch
                    .pinned_source_vertices()
                    .map(|v| narrow(f.native[&(v as usize)]))
                    .collect::<Result<Vec<_>, _>>()?;
                previous_caps = caps.clone();
                frame.push(DriverFrame {
                    attachments,
                    capsules: caps,
                });
            }
            subframes.push(frame);
        }
        let playback = ReviewedPlayback::new_strict(
            device.clone(),
            queue.clone(),
            patch,
            config,
            frames[1..].to_vec(),
            subframes,
        )?;
        Ok(Self {
            review: review.clone(),
            device,
            queue,
            playback,
            frames,
            time_seconds,
            pinned,
            held_out,
        })
    }
    /// Seek only the private solver; validate same exact accepted bake before
    /// returning any world-space sparse candidate. No primary rows emitted.
    pub fn seek(
        &mut self,
        owner: &NativeRetarget,
        bake: &RetargetBake,
        tick: u32,
    ) -> Result<SurfaceCandidate, ClothCandidateError> {
        let i = tick as usize;
        let time = *self
            .time_seconds
            .get(i)
            .ok_or(ClothCandidateError::InvalidSelection)?;
        let zero = bake.sample(0.).map_err(|_| ClothCandidateError::Stale)?;
        if scope_identity(owner, bake, &self.review.selection.source, 0., &zero)?
            != self.review.scope
        {
            return Err(ClothCandidateError::Stale);
        }
        let g = Geometry::open(owner, &self.review.selection.source)?;
        selected_vertices(&g, &self.review.selection)?;
        let scope = scope_identity(
            owner,
            bake,
            &self.review.selection.source,
            time,
            &bake.sample(time).map_err(|_| ClothCandidateError::Stale)?,
        )?;
        self.playback.seek(tick)?;
        let patch = self.playback.patch();
        let count = patch
            .source_to_simulation()
            .iter()
            .max()
            .copied()
            .ok_or(ClothCandidateError::Readback)? as usize
            + 1;
        let positions =
            read_positions(&self.device, &self.queue, self.playback.positions(), count)?;
        let lookup = patch
            .source_vertices()
            .iter()
            .copied()
            .zip(patch.source_to_simulation().iter().copied())
            .collect::<BTreeMap<_, _>>();
        let mut max_pin_error_m = 0_f64;
        for (v, wanted) in patch
            .pinned_source_vertices()
            .zip(&self.frames[i].attachments)
        {
            let actual = positions[lookup[&v] as usize];
            let err = norm(sub(actual.map(f64::from), wanted.map(f64::from)));
            if err > PIN_TOL_M {
                return Err(ClothCandidateError::PinDrift {
                    source_vertex: v,
                    simulation_vertex: lookup[&v],
                    expected: *wanted,
                    actual,
                    error_m: err,
                });
            }
            max_pin_error_m = max_pin_error_m.max(err);
        }
        let mut max_proxy_penetration_m = 0_f64;
        let mut output = Vec::new();
        for (&v, &j) in &lookup {
            if self.pinned.contains(&v) {
                continue;
            }
            let p = positions[j as usize];
            for c in &self.frames[i].capsules {
                max_proxy_penetration_m = max_proxy_penetration_m.max(capsule_depth(p, c));
            }
            output.push((v, p));
        }
        if max_proxy_penetration_m > self.review.selection.collision_tolerance_m {
            return Err(ClothCandidateError::ColliderPenetration);
        }
        // Held-out rows explicitly disjoint from all non-pinned overrides.
        // Renderer-facing baseline is evaluated from exact source identity;
        // consumer must independently prove that its actual draw preserves it.
        if self.held_out[i]
            .iter()
            .any(|(v, _)| output.binary_search_by_key(v, |(v, _)| *v).is_ok())
            || g.raw_points.len() < lookup.len()
        {
            return Err(ClothCandidateError::Stale);
        }
        // Canonical corner rows can share their source position; the exact
        // admitted native vertex slot is established above. Keep one record
        // for every affected source corner (including unused authored rows).
        let corner_overrides = g
            .primitive
            .corner_to_position
            .iter()
            .enumerate()
            .filter_map(|(i, &source_position)| {
                output
                    .binary_search_by_key(&source_position, |(v, _)| *v)
                    .ok()
                    .map(|j| CornerOverride {
                        source_corner: i as u32,
                        source_position,
                        native_vertex: source_position,
                        world_position: output[j].1,
                    })
            })
            .collect();
        let mut edge_ratios = Vec::new();
        let mut unique = BTreeSet::new();
        let rest = patch.simulation_rest_positions();
        for &[a, b, c] in patch.simulation_faces() {
            for (u, v) in [(a, b), (b, c), (c, a)] {
                if !unique.insert([u.min(v), u.max(v)]) {
                    continue;
                }
                let [u, v] = [u as usize, v as usize];
                let before = norm(sub(rest[u].map(f64::from), rest[v].map(f64::from)));
                let after = norm(sub(
                    positions[u].map(f64::from),
                    positions[v].map(f64::from),
                ));
                if !before.is_finite() || before <= 1e-8 || !after.is_finite() {
                    return Err(ClothCandidateError::Readback);
                }
                edge_ratios.push(after / before);
            }
        }
        edge_ratios.sort_by(f64::total_cmp);
        if edge_ratios.is_empty() {
            return Err(ClothCandidateError::Readback);
        }
        let p95 = edge_ratios[((edge_ratios.len() - 1) as f64 * 0.95).ceil() as usize];
        Ok(SurfaceCandidate {
            scope,
            tick,
            time_seconds: time,
            source_positions_world: output,
            affected_source_faces: patch.source_faces().to_vec(),
            corner_overrides,
            held_out_native_positions_world: self.held_out[i].clone(),
            max_pin_error_m,
            max_proxy_penetration_m,
            min_edge_ratio_to_initial: edge_ratios[0],
            max_edge_ratio_to_initial: *edge_ratios.last().ok_or(ClothCandidateError::Readback)?,
            p95_edge_ratio_to_initial: p95,
        })
    }
    pub fn seek_viewport(
        &mut self,
        owner: &NativeRetarget,
        bake: &RetargetBake,
        tick: u32,
    ) -> Result<PrivateClothViewportFrame, ClothCandidateError> {
        let c = self.seek(owner, bake, tick)?;
        let rows = bake
            .sample(c.time_seconds)
            .map_err(|_| ClothCandidateError::Stale)?;
        if c.corner_overrides.iter().any(|r| {
            r.native_vertex != r.source_position
                || c.source_positions_world
                    .binary_search_by_key(&r.source_position, |(i, _)| *i)
                    .ok()
                    .is_none_or(|i| c.source_positions_world[i].1 != r.world_position)
        }) {
            return Err(ClothCandidateError::Stale);
        }
        Ok(PrivateClothViewportFrame {
            prepared: owner.prepared.clone(),
            time: c.time_seconds as f32,
            rows,
            input: mesh2motion_rust_fork_desktop_wgpu_renderer::ClothSurfaceInput {
                positions: c.source_positions_world,
                selected_faces: c.affected_source_faces,
                reviewed_groups: self.review.selection.reviewed_coincident_groups.clone(),
                held_out: c.held_out_native_positions_world,
            },
        })
    }
    pub fn export(&self) -> Result<(), ClothCandidateError> {
        Err(ClothCandidateError::ExportUnsupported)
    }
}
fn read_positions(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buf: &wgpu::Buffer,
    count: usize,
) -> Result<Vec<[f32; 3]>, ClothCandidateError> {
    let size = count.checked_mul(16).ok_or(ClothCandidateError::Budget)? as u64;
    if count == 0 || count > MAX_REVIEWED_POINTS || buf.size() != size {
        return Err(ClothCandidateError::Readback);
    }
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("private reviewed cloth readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("private reviewed cloth readback"),
    });
    enc.copy_buffer_to_buffer(buf, 0, &stage, 0, size);
    queue.submit(Some(enc.finish()));
    let slice = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| ClothCandidateError::Readback)?
        .map_err(|_| ClothCandidateError::Readback)?;
    let bytes = slice.get_mapped_range();
    let (rows, remainder) = bytes.as_chunks::<16>();
    if !remainder.is_empty() {
        return Err(ClothCandidateError::Readback);
    }
    let result = rows
        .iter()
        .map(|row| {
            [0, 4, 8].map(|i| {
                f32::from_le_bytes(row[i..i + 4].try_into().expect("fixed-width readback"))
            })
        })
        .collect::<Vec<_>>();
    drop(bytes);
    stage.unmap();
    if result.len() != count
        || result
            .iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 100_000.)
    {
        return Err(ClothCandidateError::Readback);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capsule_proxy_depth_handles_sphere_and_segment() {
        let mut c = Collider {
            start: [0.; 3],
            end: [0.; 3],
            radius: 1.,
            velocity: [0.; 3],
        };
        assert_eq!(capsule_depth([0.5, 0., 0.], &c), 0.5);
        assert_eq!(capsule_depth([2., 0., 0.], &c), 0.);
        c.end = [2., 0., 0.];
        assert_eq!(capsule_depth([1., 0.5, 0.], &c), 0.5);
        assert_eq!(capsule_depth([3., 0., 0.], &c), 0.);
    }
}
