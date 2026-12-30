//! Private bridge between an explicitly accepted branch-only geometry rig,
//! the actual installed stock-family primary clip adapter, and a positional
//! rod solver. No motion, material parameters, dynamics, or automatic
//! anatomical membership are inferred here. Solver provenance/physical
//! validation must be supplied by the actual runtime that reads the GPU.
use super::{snapshot_sha, BranchExtendedDraft};
use crate::{catalog::Assets, display_adjustment, display_export, full_glb_export};
use m2m_document::{AnimationProperty, Interpolation};
use m2m_glb_animation_export::{write_animation_glb, PreparedClip, PreparedTrack};
use m2m_scene::{Affine64, NodeId};
use m2m_skeleton_edit::math::{Mat4 as Matrix64, Quat, Vec3};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    Animation, ChannelTrack, Interpolation as RenderInterpolation, NodeTrack, SkinnedRig,
};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

const MAX_FRAMES: usize = 4096;
const FRAME_TOL: f64 = 5e-5; // metre tolerance, actual native Float32 palette replay
const DIRECTION_TOL: f64 = 5e-5; // dimensionless unit-vector residual
                                 // Conservative relative FP32 conditioning budget. The native position
                                 // replay independently enforces the much tighter absolute metre tolerance.
const AFFINE_RELATIVE_BUDGET: f64 = 1e-3;
type Point = [f64; 3];

#[derive(Clone, Debug)]
pub struct BranchParticleChain {
    pub donor_slot: usize,
    pub donor_node: NodeId,
    pub joint_slots: Range<usize>,
    pub joint_nodes: Vec<NodeId>,
    /// Dense row ordering of the actual positional solver input/readback.
    pub particle_rows: Range<usize>,
    /// Exact first appended joint's admitted parent-local offset, metres
    /// in the fitted skeleton coordinate system.
    pub donor_local_root_offset: Point,
}

#[derive(Clone, Debug)]
struct LocalSample {
    translation: [f32; 3],
    rotation: [f32; 4],
}

/// This struct can only be produced by the bridge. It is not a GPU receipt:
/// the calling runtime must independently prove that input rows were read
/// from the accepted actual rod solver, not composed from a desired motion.
#[derive(Clone, Debug)]
pub struct BranchSolverFrame {
    context: String,
    time: f32,
    positions: Vec<Point>,
    locals: Vec<LocalSample>,
    max_pin_error_m: f64,
    max_delta_from_locked_m: Vec<f64>,
}

pub struct BranchSecondaryArtifacts {
    pub locked_glb: Vec<u8>,
    pub simulated_glb: Vec<u8>,
    pub clip_sha256: String,
    pub clip_file: String,
    pub frame_count: usize,
    pub duration_seconds: f32,
    pub primary_track_count: usize,
    pub max_root_pin_error_m: f64,
    pub max_native_fk_error_m: f64,
    /// Diagnostic distance from the same donor-driven, branch-locked
    /// control at recorded times. Not strain, contact or physics validation.
    pub max_delta_from_locked_m: Vec<f64>,
}

/// Explicit orientation policy: shortest swing in each solved parent's
/// LOCAL coordinate system, from the admitted outgoing rest direction to
/// the physical edge transformed by the full inverse parent affine. The
/// source nonuniform linear map is preserved, not extracted as a guessed
/// world quaternion. This is a deterministic positional pose convention,
/// not a torsional solver. The terminal has identity local rotation and
/// inherits the solved parent; antiparallel ambiguity is still refused.
/// The rod rest metric is fixed at source t=0; later animation drives root
/// pins, not changing the intrinsic material or scaling simulated edges.
/// Every exact local translation records physical segment length/direction.
pub struct BranchSecondaryBridge<'a> {
    candidate: &'a BranchExtendedDraft,
    driver: SkinnedRig,
    chains: Vec<BranchParticleChain>,
    bind_worlds: Vec<Affine64>,
    context: String,
    clip_sha256: String,
    clip_file: String,
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: Point, b: Point) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: Point) -> f64 {
    dot(a, a).sqrt()
}
fn unit(v: Point) -> Result<Point, String> {
    let n = norm(v);
    if !n.is_finite() || n <= 1e-8 {
        return Err("Degenerate reviewed or simulated rod segment".into());
    }
    Ok(v.map(|x| x / n))
}
fn origin(m: Affine64) -> Point {
    [m.0[9], m.0[10], m.0[11]]
}
fn to_f32<const N: usize>(v: [f64; N]) -> Result<[f32; N], String> {
    let x = v.map(|v| v as f32);
    if !x.iter().all(|v| v.is_finite()) {
        return Err("Secondary pose Float32 overflow".into());
    }
    Ok(x)
}
fn affine(a: [f32; 16]) -> Result<Affine64, String> {
    if !a.iter().all(|v| v.is_finite()) || [a[3], a[7], a[11], a[15]] != [0., 0., 0., 1.] {
        return Err("Native skin transform is not finite affine".into());
    }
    Ok(Affine64(
        [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(a[i])),
    ))
}
fn from_trs(t: Point, q: Quat, s: f64) -> Affine64 {
    let a = Matrix64::from_trs(Vec3(t), q, Vec3([s; 3])).0;
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|j| a[j]))
}
/// Certify and use the actual full affine inverse. Frobenius condition
/// number bounds the 2-norm condition number, including nonuniform scale
/// and shear, without changing the map. Reject orientation reversal and
/// excessive amplification of Float32 source/render rounding.
fn checked_inverse(m: Affine64) -> Result<(Affine64, f64, f64), String> {
    if !m.finite() {
        return Err("Invalid primary/solved parent affine".into());
    }
    let [a, d, g, b, e, h, c, f, i, ..] = m.0;
    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let inverse = m
        .inverse()
        .ok_or_else(|| format!("Singular parent affine: {m:?}"))?;
    let frobenius = |v: Affine64| v.0[..9].iter().map(|x| x * x).sum::<f64>().sqrt();
    let condition = frobenius(m) * frobenius(inverse);
    if !determinant.is_finite()
        || determinant <= 0.
        || !condition.is_finite()
        || condition * f64::from(f32::EPSILON) > AFFINE_RELATIVE_BUDGET
    {
        return Err(format!(
            "Parent affine orientation/conditioning refused: det={determinant}, cond_F={condition}, affine={m:?}"
        ));
    }
    Ok((inverse, determinant, condition))
}
fn swing(from: Point, to: Point) -> Result<Quat, String> {
    let a = unit(from)?;
    let b = unit(to)?;
    let w = 1. + dot(a, b);
    // No arbitrary antiparallel axis. Positions alone cannot resolve it.
    if w <= 1e-8 {
        return Err("Antiparallel secondary swing has unreviewed twist axis".into());
    }
    let [x, y, z] = cross(a, b);
    Ok(Quat([x, y, z, w]).normalize())
}
/// Solve one local rotation and translation entirely in the full parent
/// coordinate system. The child rest offset provides the reference axis;
/// both the target position and physical edge are independent readbacks.
fn solve_local(
    parent_world: Affine64,
    point: Point,
    outgoing: Option<(Point, Point)>, // (admitted local offset, actual next point)
) -> Result<(LocalSample, Affine64), String> {
    let (parent_inverse, _, _) = checked_inverse(parent_world)?;
    let translation = parent_inverse.transform_point(point);
    let rotation = if let Some((rest_offset, next_point)) = outgoing {
        let local_direction = parent_inverse.transform_vector(sub(next_point, point));
        swing(rest_offset, local_direction)?
    } else {
        Quat([0., 0., 0., 1.])
    };
    let local = LocalSample {
        translation: to_f32(translation)?,
        rotation: to_f32(rotation.0)?,
    };
    let world = parent_world.compose(from_trs(
        local.translation.map(f64::from),
        Quat(local.rotation.map(f64::from)),
        1.,
    ));
    checked_inverse(world)?;
    if norm(sub(origin(world), point)) > FRAME_TOL {
        return Err("Simulated point not representable by native local TRS".into());
    }
    if let Some((rest_offset, next_point)) = outgoing {
        let expected = unit(sub(next_point, point))?;
        let realized = unit(world.transform_vector(rest_offset))?;
        if norm(sub(realized, expected)) > DIRECTION_TOL {
            return Err("Local orientation does not realize actual physical edge".into());
        }
    }
    Ok((local, world))
}
fn node_id(index: usize) -> Result<NodeId, String> {
    Ok(NodeId::new(
        u32::try_from(index).map_err(|_| "Node ID exceeds bound")?,
    ))
}
fn palette_worlds(rig: &SkinnedRig, matrices: &[[f32; 16]]) -> Result<Vec<Affine64>, String> {
    if matrices.len() != rig.joint_nodes.len() || matrices.len() != rig.inverse_bind.len() {
        return Err("Native skin palette extent changed".into());
    }
    matrices
        .iter()
        .zip(&rig.inverse_bind)
        .map(|(&skin, bind)| {
            Ok(affine(skin)?.compose(
                affine(bind.to_array())?
                    .inverse()
                    .ok_or("Singular inverse bind")?,
            ))
        })
        .collect()
}
fn checked_time(time: f32, duration: f32) -> Result<(), String> {
    if !time.is_finite() || time < 0. || time > duration {
        return Err("Secondary sample outside actual primary clip".into());
    }
    Ok(())
}
fn check_scope(candidate: &BranchExtendedDraft) -> Result<(), String> {
    if !candidate.accepted()
        || snapshot_sha(&candidate.candidate).map_err(|e| format!("{e:?}"))?
            != candidate.scope().source_sha256
    {
        return Err("Secondary motion requires exact accepted immutable custom rig".into());
    }
    Ok(())
}

impl<'a> BranchSecondaryBridge<'a> {
    /// Explicit file ID and SHA are required. No Fish/model names are
    /// hardcoded in the bridge; the actual current family catalog resolves
    /// the clip, using the installed weight-test track cleaning but no second
    /// position scale: the accepted fitted root already owns that transform.
    pub fn prepare(
        candidate: &'a BranchExtendedDraft,
        assets: &Assets,
        clip_file: &str,
        expected_sha256: &str,
    ) -> Result<Self, String> {
        check_scope(candidate)?;
        let draft = &candidate.candidate;
        let mut clips = assets
            .catalog
            .animations_for(draft.family)
            .iter()
            .filter(|a| a.file == clip_file);
        let clip = clips
            .next()
            .ok_or("Exact primary clip absent from fitted-family catalog")?;
        if clips.next().is_some() {
            return Err("Ambiguous primary clip ID".into());
        }
        let bytes = display_export::bounded(&assets.path(&clip.file)?)?;
        let clip_sha256 = display_adjustment::sha(&bytes);
        if clip_sha256 != expected_sha256 {
            return Err("Primary source clip hash mismatch".into());
        }
        let glb = m2m_glb::parse_glb(&bytes).map_err(|e| e.to_string())?;
        let animations = glb.json()["animations"]
            .as_array()
            .ok_or("Primary clip missing")?;
        if animations.len() != 1 || animations[0]["name"].as_str() != Some(clip.name.as_str()) {
            return Err("Primary clip identity differs from exact catalog".into());
        }
        // RiggingDraft::prepare fits top-level node TRS and inverse binds.
        // Its descendants retain source-local units. Do not pre-scale their
        // absolute tracking translations again, as the temporary weight-test
        // display adapter does for its own historical workflow.
        let primary = display_adjustment::weight_test_animation(&bytes, &draft.tracking_name, 1.)?;
        if primary.tracks.is_empty() || !primary.duration.is_finite() || primary.duration <= 0. {
            return Err("Empty or invalid primary clip".into());
        }
        let rig = candidate.preview();
        let scene = crate::rigging_edit::scene(rig)?;
        let unique = rig.joint_names.iter().collect::<BTreeSet<_>>();
        let node_set = rig.joint_nodes.iter().collect::<BTreeSet<_>>();
        if rig.animation.is_some()
            || unique.len() != rig.joint_names.len()
            || node_set.len() != rig.joint_nodes.len()
            || rig.joint_names.len() != rig.joint_nodes.len()
            || rig.inverse_bind.len() != rig.joint_nodes.len()
        {
            return Err("Ambiguous or already animated admitted palette".into());
        }
        for (slot, name) in rig.joint_names.iter().enumerate() {
            let node = rig.joint_nodes[slot];
            if rig.nodes.get(node).is_none_or(|n| &n.name != name)
                || rig.nodes.iter().filter(|n| &n.name == name).count() != 1
            {
                return Err("Primary name-to-exact-node identity ambiguous".into());
            }
        }
        // The native renderer's installed adapter addresses stock tracks
        // by names. Certify the exact one-to-one binding here, never retarget
        // a primary channel onto a newly appended branch or drop a track.
        let originals = rig.joint_names[..candidate.prior_joint_count()]
            .iter()
            .collect::<BTreeSet<_>>();
        if primary.tracks.keys().any(|name| !originals.contains(name)) {
            return Err("Primary clip track does not bind to exact original joint".into());
        }
        // A primary track on a fitted top-level node could replace the fit
        // itself. This bridge only admits preserved root ancestry; do not
        // manufacture an extra scale/offset to rescue unsupported roots.
        let children = rig
            .nodes
            .iter()
            .flat_map(|node| node.children.iter().copied())
            .collect::<BTreeSet<_>>();
        if rig
            .nodes
            .iter()
            .enumerate()
            .any(|(i, node)| !children.contains(&i) && primary.tracks.contains_key(&node.name))
        {
            return Err("Primary track would replace the fitted root transform".into());
        }
        let bind_worlds = rig
            .joint_nodes
            .iter()
            .map(|&i| scene.world(node_id(i)?).ok_or("Missing bind world".into()))
            .collect::<Result<Vec<_>, String>>()?;
        let mut expected = candidate.prior_joint_count();
        let mut particles = 0usize;
        let mut chains = Vec::new();
        for receipt in candidate.branches() {
            let slots = receipt.joint_slots.clone();
            if slots.start != expected
                || slots.end > rig.joint_nodes.len()
                || slots.len() < 2
                || receipt.parent.slot >= candidate.prior_joint_count()
                || node_id(rig.joint_nodes[receipt.parent.slot])? != receipt.parent.node
            {
                return Err("Invalid accepted branch receipt topology".into());
            }
            checked_inverse(bind_worlds[receipt.parent.slot])?;
            let mut ids = Vec::new();
            let mut parent = receipt.parent.node;
            for slot in slots.clone() {
                let id = node_id(rig.joint_nodes[slot])?;
                let node = &scene.scene().nodes[id.index()];
                if node.parent != Some(parent)
                    || rig.nodes[id.index()].rotation != [0., 0., 0., 1.]
                    || rig.nodes[id.index()].scale != [1.; 3]
                    || (slot + 1 < slots.end
                        && rig.nodes[id.index()].children != [rig.joint_nodes[slot + 1]])
                    || (slot + 1 == slots.end && !rig.nodes[id.index()].children.is_empty())
                {
                    return Err(
                        "Secondary bridge admits only explicit translation-only independent chains"
                            .into(),
                    );
                }
                ids.push(id);
                parent = id;
            }
            let root_offset = rig.nodes[ids[0].index()].translation.map(f64::from);
            chains.push(BranchParticleChain {
                donor_slot: receipt.parent.slot,
                donor_node: receipt.parent.node,
                joint_slots: slots.clone(),
                joint_nodes: ids,
                particle_rows: particles..particles + slots.len(),
                donor_local_root_offset: root_offset,
            });
            particles += slots.len();
            expected = slots.end;
        }
        if chains.is_empty() || expected != rig.joint_nodes.len() {
            return Err("Incomplete accepted branch records".into());
        }
        let mut driver = rig.clone();
        driver.animation = Some(primary);
        let context = display_adjustment::sha(
            &serde_json::to_vec(&serde_json::json!([
                candidate.identifier(),
                candidate.scope().revision,
                candidate.scope().source_sha256,
                candidate
                    .branches()
                    .iter()
                    .map(|b| serde_json::json!([
                        b.parent.node.index(),
                        b.joint_slots.start,
                        b.joint_slots.end,
                        b.source_point_rows
                    ]))
                    .collect::<Vec<_>>(),
                clip_sha256,
                "source-local-track-values-with-preserved-fitted-root",
                "full-affine-parent-local-swing-fixed-t0-rod-rest"
            ]))
            .map_err(|e| e.to_string())?,
        );
        let result = Self {
            candidate,
            driver,
            chains,
            bind_worlds,
            context,
            clip_sha256,
            clip_file: clip_file.into(),
        };
        // The solver's fixed intrinsic rest is the actual complete t=0
        // source pose, including its nonuniform affine ancestor transform.
        // Subsequent source motion changes pins only, never rod material.
        result.driver_worlds(0.)?;
        Ok(result)
    }
    pub fn branches(&self) -> &[BranchParticleChain] {
        &self.chains
    }
    pub fn duration(&self) -> f32 {
        self.driver.duration()
    }
    pub(super) fn collision_candidate(&self) -> &BranchExtendedDraft {
        self.candidate
    }
    pub(super) fn collision_context(&self) -> &str {
        &self.context
    }
    pub fn primary_driver(&self) -> &SkinnedRig {
        &self.driver
    }
    fn driver_worlds(&self, time: f32) -> Result<Vec<Affine64>, String> {
        checked_time(time, self.duration())?;
        let worlds = palette_worlds(&self.driver, &self.driver.skin_matrices(time))?;
        for c in &self.chains {
            let donor = worlds[c.donor_slot];
            checked_inverse(donor)?;
            // All appended locals are translation-only prior to simulation;
            // this explicit FK checks their actual palette realization.
            for slot in c.joint_slots.clone() {
                let target = donor.compose(
                    checked_inverse(self.bind_worlds[c.donor_slot])?
                        .0
                        .compose(self.bind_worlds[slot]),
                );
                if target.max_abs_difference(worlds[slot]) > FRAME_TOL {
                    return Err(
                        "Driver FK branch does not match exact admitted donor-local offset".into(),
                    );
                }
            }
        }
        Ok(worlds)
    }
    /// Full donor affine, determinant and Frobenius condition bound, in
    /// exact receipt order. None means admitted bind; Some(t) actual driver.
    pub fn donor_affine_diagnostics(
        &self,
        time: Option<f32>,
    ) -> Result<Vec<([f64; 12], f64, f64)>, String> {
        let worlds = match time {
            Some(t) => self.driver_worlds(t)?,
            None => self.bind_worlds.clone(),
        };
        self.chains
            .iter()
            .map(|c| {
                let m = worlds[c.donor_slot];
                let (_, determinant, condition) = checked_inverse(m)?;
                Ok((m.0, determinant, condition))
            })
            .collect()
    }
    fn positions_for(&self, worlds: &[Affine64]) -> Vec<Point> {
        self.chains
            .iter()
            .flat_map(|c| c.joint_slots.clone().map(|s| origin(worlds[s])))
            .collect()
    }
    /// Reuse exact accepted source-region, row and t0 donor authorities.
    /// Input intents are separately reviewed geometry membership, not inferred
    /// anatomy; a mismatched receipt is rejected before material derivation.
    pub fn reviewed_rod_material(
        &self,
        intents: &[super::BranchReviewIntent],
        review: m2m_deform_physics::reviewed_rod_material::MaterialReview,
    ) -> Result<Vec<m2m_deform_physics::reviewed_rod_material::DerivedRodMaterial>, String> {
        use crate::import_scene::SourceScene;
        use m2m_deform_physics::reviewed_rod_material::ReviewedSectionComponent;
        check_scope(self.candidate)?;
        let draft = &self.candidate.candidate;
        let SourceScene::Glb(source) = &draft.model.source else {
            return Err("Reviewed section requires exact contained GLB".into());
        };
        if intents.len() != self.chains.len() {
            return Err("Material intent inventory differs from accepted branches".into());
        }
        let worlds = self.driver_worlds(0.)?;
        let initial = self.initial_positions()?;
        intents
            .iter()
            .zip(self.candidate.branches())
            .zip(&self.chains)
            .map(|((intent, receipt), chain)| {
                if intent.scope != *self.candidate.scope()
                    || intent.parent != receipt.parent
                    || intent.component.instance != receipt.instance
                    || intent.component.primitive != receipt.primitive
                {
                    return Err("Reviewed section intent identity mismatch".into());
                }
                let rows = super::component_rows(draft, &intent.component)
                    .map_err(|e| format!("{e:?}"))?;
                if rows.source_point_rows != receipt.source_point_rows
                    || rows.selected != receipt.selected_rows
                {
                    return Err("Reviewed section source rows differ from accepted branch".into());
                }
                let primitive = &source.scene().primitives[receipt.primitive.index()];
                let geometry = source
                    .geometry_world(receipt.instance)
                    .ok_or("Missing source geometry world")?;
                let reflected = crate::import_scene::reflected_affine(geometry)?;
                let align =
                    Affine64::translation(draft.model_position).compose(draft.geometry_transform);
                let positions = primitive
                    .positions
                    .iter()
                    .map(|&p| align.transform_point(geometry.transform_point(p)))
                    .collect::<Vec<_>>();
                let triangles = primitive
                    .triangles
                    .iter()
                    .map(|&tri| {
                        let mut tri =
                            tri.map(|corner| primitive.corner_to_position[corner as usize]);
                        if reflected {
                            tri.swap(1, 2);
                        }
                        tri
                    })
                    .collect::<Vec<_>>();
                let component = ReviewedSectionComponent::from_source_points(
                    &positions,
                    &triangles,
                    &intent.component.points,
                    &intent.component.equivalent_points,
                )
                .map_err(|e| format!("Section membership: {e:?}"))?;
                let donor = worlds[chain.donor_slot]
                    .compose(checked_inverse(self.bind_worlds[chain.donor_slot])?.0);
                let points = initial[chain.particle_rows.clone()]
                    .iter()
                    .map(|p| p.map(f64::from))
                    .collect::<Vec<_>>();
                component
                    .map_positions(|p| donor.transform_point(p))
                    .and_then(|c| c.derive(&points, review))
                    .map_err(|e| format!("Reviewed branch material: {e:?}"))
            })
            .collect()
    }
    /// Independent reload of actual baked native clips. Sample both authored
    /// keys and their midpoints; no claim of continuous interval guarantees.
    pub fn check_baked_axial_samples(
        &self,
        bytes: &[u8],
        times: &[f32],
        monitor: &m2m_deform_physics::rod_strain::AxialStrainMonitor,
    ) -> Result<(), String> {
        let rig = SkinnedRig::load_bytes(bytes, Some(bytes)).map_err(|e| e.to_string())?;
        if rig.joint_names != self.driver.joint_names
            || times.len() < 2
            || times.len() > MAX_FRAMES
            || times.first() != Some(&0.)
            || times.last() != Some(&self.duration())
            || times.windows(2).any(|p| p[0] >= p[1])
        {
            return Err("Baked axial sample scope mismatch".into());
        }
        for time in times
            .iter()
            .copied()
            .chain(times.windows(2).map(|p| p[0] + (p[1] - p[0]) * 0.5))
        {
            checked_time(time, self.duration())?;
            let worlds = palette_worlds(&rig, &rig.skin_matrices(time))?;
            monitor
                .inspect_points(&self.positions_for(&worlds))
                .map_err(|e| format!("Baked axial sample {time}: {e:?}"))?;
        }
        Ok(())
    }
    pub fn bind_positions(&self) -> Result<Vec<[f32; 3]>, String> {
        self.positions_for(&self.bind_worlds)
            .into_iter()
            .map(to_f32)
            .collect()
    }
    pub fn driven_positions(&self, time: f32) -> Result<Vec<[f32; 3]>, String> {
        self.positions_for(&self.driver_worlds(time)?)
            .into_iter()
            .map(to_f32)
            .collect()
    }
    pub fn initial_positions(&self) -> Result<Vec<[f32; 3]>, String> {
        self.driven_positions(0.)
    }
    pub fn pinned(&self) -> Vec<bool> {
        let mut pinned = vec![
            false;
            self.candidate.preview().joint_nodes.len()
                - self.candidate.prior_joint_count()
        ];
        for branch in &self.chains {
            pinned[branch.particle_rows.start] = true;
        }
        pinned
    }
    pub fn pin_targets(&self, time: f32) -> Result<Vec<[f32; 4]>, String> {
        let worlds = self.driver_worlds(time)?;
        let mut rows = vec![[0.; 4]; self.pinned().len()];
        for branch in &self.chains {
            let target =
                to_f32(worlds[branch.donor_slot].transform_point(branch.donor_local_root_offset))?;
            let [x, y, z] = target;
            rows[branch.particle_rows.start] = [x, y, z, 1.];
        }
        Ok(rows)
    }
    /// Input must be the actual accepted solver readback [xyz,mass] in the
    /// same dense row order. Mass is not a pose value and must remain
    /// positive and finite. Re-readback of the complete baked native rig
    /// is performed by finish at every accepted frame.
    pub fn record_solver_frame(
        &self,
        time: f32,
        rows: &[[f32; 4]],
    ) -> Result<BranchSolverFrame, String> {
        let worlds = self.driver_worlds(time)?;
        let expected = self.pin_targets(time)?;
        if rows.len() != expected.len()
            || rows
                .iter()
                .any(|r| !r.iter().all(|v| v.is_finite()) || r[3] <= 0.)
        {
            return Err("Malformed or nonfinite accepted solver readback".into());
        }
        let points = rows
            .iter()
            .map(|v| [v[0], v[1], v[2]].map(f64::from))
            .collect::<Vec<_>>();
        let locked = self.positions_for(&worlds);
        let mut locals = Vec::with_capacity(points.len());
        let mut max_pin: f64 = 0.;
        let mut max_delta = Vec::new();
        for c in &self.chains {
            let range = c.particle_rows.clone();
            let start = range.start;
            let xyz = expected[start];
            let pin = norm(sub(points[start], [xyz[0], xyz[1], xyz[2]].map(f64::from)));
            if pin > FRAME_TOL {
                return Err("Solver root differs from exact primary FK pin target".into());
            }
            max_pin = max_pin.max(pin);
            max_delta.push(
                range
                    .clone()
                    .map(|i| norm(sub(points[i], locked[i])))
                    .fold(0., f64::max),
            );
            let mut parent_world = worlds[c.donor_slot];
            for i in range.clone() {
                let outgoing = if i + 1 < range.end {
                    let child = c.joint_nodes[i + 1 - start];
                    let rest = self.driver.nodes[child.index()].translation.map(f64::from);
                    Some((rest, points[i + 1]))
                } else {
                    None
                };
                let (local, world) = solve_local(parent_world, points[i], outgoing)?;
                parent_world = world;
                locals.push(local);
            }
        }
        Ok(BranchSolverFrame {
            context: self.context.clone(),
            time,
            positions: points,
            locals,
            max_pin_error_m: max_pin,
            max_delta_from_locked_m: max_delta,
        })
    }
    pub fn finish(
        &self,
        label: &str,
        frames: &[BranchSolverFrame],
    ) -> Result<BranchSecondaryArtifacts, String> {
        check_scope(self.candidate)?;
        if label.trim().is_empty()
            || frames.len() < 2
            || frames.len() > MAX_FRAMES
            || frames.first().is_none_or(|f| f.time != 0.)
            || frames.last().is_none_or(|f| f.time != self.duration())
            || frames.windows(2).any(|p| p[0].time >= p[1].time)
            || frames.iter().any(|f| f.context != self.context)
        {
            return Err("Secondary export requires exact ordered full primary-clip samples".into());
        }
        let mut animation = self
            .driver
            .animation
            .clone()
            .ok_or("Primary animation unavailable")?;
        let primary_track_count = animation.tracks.len();
        let times = frames.iter().map(|f| f.time).collect::<Vec<_>>();
        for c in &self.chains {
            for (slot, row) in c.joint_slots.clone().zip(c.particle_rows.clone()) {
                let name = self.driver.joint_names[slot].clone();
                let mut rotations = Vec::with_capacity(frames.len());
                for f in frames {
                    let mut q = f.locals[row].rotation;
                    if rotations.last().is_some_and(|last: &[f32; 4]| {
                        last.iter().zip(q).map(|(&a, b)| a * b).sum::<f32>() < 0.
                    }) {
                        q = q.map(|v| -v);
                    }
                    rotations.push(q);
                }
                if animation
                    .tracks
                    .insert(
                        name,
                        NodeTrack {
                            rotations: Some(ChannelTrack {
                                times: times.clone(),
                                values: rotations,
                                interpolation: RenderInterpolation::Linear,
                            }),
                            translations: Some(ChannelTrack {
                                times: times.clone(),
                                values: frames.iter().map(|f| f.locals[row].translation).collect(),
                                interpolation: RenderInterpolation::Linear,
                            }),
                            scales: None,
                        },
                    )
                    .is_some()
                {
                    return Err("Physical track would replace actual primary channel".into());
                }
            }
        }
        let mut rendered = self.driver.clone();
        rendered.animation = Some(animation.clone());
        let mut max_fk: f64 = 0.;
        let mut max_pin: f64 = 0.;
        let mut max_delta = vec![0f64; self.chains.len()];
        for f in frames {
            let primary = self.driver.skin_matrices(f.time);
            let physical = rendered.skin_matrices(f.time);
            if primary[..self.candidate.prior_joint_count()]
                != physical[..self.candidate.prior_joint_count()]
            {
                return Err("Held-out primary skin matrices changed".into());
            }
            let actual = palette_worlds(&rendered, &physical)?;
            for (a, b) in self.positions_for(&actual).iter().zip(&f.positions) {
                let error = norm(sub(*a, *b));
                if error > FRAME_TOL {
                    return Err(
                        "Actual native skin FK differs from accepted solver readback".into(),
                    );
                }
                max_fk = max_fk.max(error);
            }
            max_pin = max_pin.max(f.max_pin_error_m);
            for (x, y) in max_delta.iter_mut().zip(&f.max_delta_from_locked_m) {
                *x = (*x).max(*y);
            }
        }
        let skin = self
            .candidate
            .export_full_skin()
            .map_err(|e| format!("{e:?}"))?;
        let primary = self
            .driver
            .animation
            .as_ref()
            .ok_or("Missing primary clip")?;
        let locked_glb = export_animation(self.candidate, &skin, label, primary)?;
        let simulated_glb = export_animation(self.candidate, &skin, label, &animation)?;
        // Independent actual GLB renderer reload. Verify the exported branch
        // tracks and heldout primary path at every recorded solver frame.
        let locked =
            SkinnedRig::load_bytes(&locked_glb, Some(&locked_glb)).map_err(|e| e.to_string())?;
        let baked = SkinnedRig::load_bytes(&simulated_glb, Some(&simulated_glb))
            .map_err(|e| e.to_string())?;
        if locked.joint_names != self.driver.joint_names
            || baked.joint_names != locked.joint_names
            || locked.indices != baked.indices
            || locked.vertices.len() != baked.vertices.len()
            || locked.vertices.iter().zip(&baked.vertices).any(|(a, b)| {
                super::vertex_bits(a) != super::vertex_bits(b)
                    || super::skin_bits(a) != super::skin_bits(b)
            })
        {
            return Err("Secondary export changed accepted skeleton/mesh/weights".into());
        }
        let old = self.candidate.prior_joint_count();
        for f in frames {
            let l = locked.skin_matrices(f.time);
            let b = baked.skin_matrices(f.time);
            let source = self.driver.skin_matrices(f.time);
            if l[..old] != b[..old]
                || l[..old].iter().zip(&source[..old]).any(|(a, b)| {
                    a.iter()
                        .zip(b)
                        .any(|(&a, &b)| (a - b).abs() > FRAME_TOL as f32)
                })
            {
                return Err("Round-trip changed held-out authored primary pose".into());
            }
            let actual = palette_worlds(&baked, &b)?;
            for (p, q) in self.positions_for(&actual).iter().zip(&f.positions) {
                let error = norm(sub(*p, *q));
                if error > FRAME_TOL {
                    return Err("Round-trip physical FK differs from accepted readback".into());
                }
                max_fk = max_fk.max(error);
            }
        }
        Ok(BranchSecondaryArtifacts {
            locked_glb,
            simulated_glb,
            clip_sha256: self.clip_sha256.clone(),
            clip_file: self.clip_file.clone(),
            frame_count: frames.len(),
            duration_seconds: self.duration(),
            primary_track_count,
            max_root_pin_error_m: max_pin,
            max_native_fk_error_m: max_fk,
            max_delta_from_locked_m: max_delta,
        })
    }
}

fn export_animation(
    candidate: &BranchExtendedDraft,
    skin: &[u8],
    label: &str,
    animation: &Animation,
) -> Result<Vec<u8>, String> {
    let trust = candidate.trusted().map_err(|e| format!("{e:?}"))?;
    let ids: HashMap<_, _> = trust
        .bones
        .iter()
        .map(|b| (b.display_name.as_str(), b.id.as_str()))
        .collect();
    let mut tracks = Vec::new();
    let mut ordered = animation.tracks.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|(name, _)| *name);
    for (name, row) in ordered {
        let id = ids
            .get(name.as_str())
            .ok_or("Exact accepted bone ID unavailable")?;
        macro_rules! track {
            ($field:ident,$property:ident,$mode:ident) => {
                if let Some(t) = &row.$field {
                    tracks.push(PreparedTrack {
                        bone_id: (*id).into(),
                        property: AnimationProperty::$property,
                        mode: match t.interpolation {
                            RenderInterpolation::Step => Interpolation::Step,
                            RenderInterpolation::Linear => Interpolation::$mode,
                        },
                        times: t.times.clone(),
                        values: t.values.iter().flatten().copied().collect(),
                    });
                }
            };
        }
        track!(rotations, Quaternion, Slerp);
        track!(translations, Position, Linear);
        track!(scales, Scale, Linear);
    }
    let clip = PreparedClip {
        rig: trust.rig.clone(),
        name: label.into(),
        duration_seconds: f64::from(animation.duration),
        tracks,
    };
    let encoded = write_animation_glb(&trust, &[clip]).map_err(|e| format!("{e}"))?;
    full_glb_export::append_animations(skin, &[(label, encoded)])
}

#[cfg(test)]
mod affine_local_tests {
    use super::*;

    #[test]
    fn full_affine_local_swing_preserves_points_and_source_linear_map() {
        // Deliberate nonuniform, nonorthogonal positive affine; not a
        // tolerance-bound approximation of a uniform parent.
        let parent = Affine64([2., 0., 0., 0.4, 1., 0., 0., 0.2, 0.5, 3., -2., 1.]);
        let point = parent.transform_point([0.1, 0.2, 0.3]);
        let next = parent.transform_point([0.2, 0.6, 0.7]);
        let rest = [0.2, 0., 0.];
        let (local, world) = solve_local(parent, point, Some((rest, next))).unwrap();
        let (inverse, _, _) = checked_inverse(parent).unwrap();
        let relative = inverse.compose(world);
        assert!(
            relative.max_abs_difference(from_trs(
                local.translation.map(f64::from),
                Quat(local.rotation.map(f64::from)),
                1.
            )) < 1e-12
        );
        let (_, det_parent, cond_parent) = checked_inverse(parent).unwrap();
        let (_, det_world, cond_world) = checked_inverse(world).unwrap();
        assert!((det_parent - det_world).abs() < 1e-6);
        assert!((cond_parent - cond_world).abs() < 1e-6);
        assert!(
            norm(sub(
                unit(world.transform_vector(rest)).unwrap(),
                unit(sub(next, point)).unwrap()
            )) < DIRECTION_TOL
        );
        let (terminal, terminal_world) = solve_local(world, next, None).unwrap();
        assert_eq!(terminal.rotation, [0., 0., 0., 1.]);
        assert!(norm(sub(origin(terminal_world), next)) < FRAME_TOL);
        assert!(solve_local(
            parent,
            point,
            Some((rest, parent.transform_point([-0.1, 0.2, 0.3])))
        )
        .is_err());
        assert!(
            checked_inverse(Affine64([-1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.])).is_err()
        );
        assert!(checked_inverse(Affine64([
            1e-12, 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.
        ]))
        .is_err());
    }
}
