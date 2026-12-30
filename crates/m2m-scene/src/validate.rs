use crate::*;
use std::{
    collections::{BTreeSet, VecDeque},
    fmt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidReference,
    InvalidValue,
    InvalidGraph,
    LimitExceeded,
    InconsistentBind,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneError {
    pub kind: ErrorKind,
    pub location: String,
    pub detail: &'static str,
}
impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at {}: {}", self.kind, self.location, self.detail)
    }
}
impl std::error::Error for SceneError {}
fn err(kind: ErrorKind, at: impl Into<String>, detail: &'static str) -> SceneError {
    SceneError {
        kind,
        location: at.into(),
        detail,
    }
}
fn check(
    ok: bool,
    kind: ErrorKind,
    at: impl Into<String>,
    detail: &'static str,
) -> Result<(), SceneError> {
    if ok {
        Ok(())
    } else {
        Err(err(kind, at, detail))
    }
}
fn finite<const N: usize>(v: [f64; N]) -> bool {
    v.iter().all(|v| v.is_finite())
}
fn nonnegative<const N: usize>(v: [f64; N]) -> bool {
    v.iter().all(|v| v.is_finite() && *v >= 0.)
}
fn unit(v: f64) -> bool {
    v.is_finite() && (0. ..=1.).contains(&v)
}
fn rate_valid(v: FrameRate) -> bool {
    v.numerator > 0 && v.denominator > 0
}
fn count(total: &mut usize, amount: usize, limit: usize, at: &str) -> Result<(), SceneError> {
    *total = total
        .checked_add(amount)
        .filter(|v| *v <= limit)
        .ok_or_else(|| err(ErrorKind::LimitExceeded, at, "aggregate limit exceeded"))?;
    Ok(())
}

/// Aggregate post-decode validation budgets. Codecs must enforce equivalent
/// budgets *before allocation* as well. Defaults are standalone domain policy,
/// not a change to current renderer/import limits.
#[derive(Debug, Clone)]
pub struct Limits {
    pub records: usize,
    pub nodes: usize,
    pub node_depth: usize,
    pub references: usize,
    pub positions: usize,
    pub corners: usize,
    pub triangles: usize,
    pub attribute_values: usize,
    pub influence_rows: usize,
    pub influences: usize,
    pub animation_keys: usize,
    pub morph_targets: usize,
    pub morph_values: usize,
    pub encoded_bytes: usize,
    pub image_pixels: usize,
    pub text_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            records: 100_000,
            nodes: 65_536,
            node_depth: 512,
            references: 1_000_000,
            positions: 1_000_000,
            corners: 3_000_000,
            triangles: 1_000_000,
            attribute_values: 12_000_000,
            influence_rows: 1_000_000,
            influences: 8_000_000,
            animation_keys: 2_000_000,
            morph_targets: 100_000,
            morph_values: 4_000_000,
            encoded_bytes: 128 * 1024 * 1024,
            image_pixels: 32 * 1024 * 1024,
            text_bytes: 8 * 1024 * 1024,
        }
    }
}
#[derive(Default)]
struct Used {
    references: usize,
    positions: usize,
    corners: usize,
    triangles: usize,
    attributes: usize,
    rows: usize,
    influences: usize,
    keys: usize,
    morph_targets: usize,
    morph_values: usize,
    encoded: usize,
    pixels: usize,
    text: usize,
}

/// Immutable data accepted by structural validation. This is not a claim that
/// a particular format or renderer can represent the complete scene.
#[derive(Debug, Clone)]
pub struct ValidatedScene {
    scene: Scene,
    world: Vec<Affine64>,
    binding_owners: Vec<NodeId>,
}
impl ValidatedScene {
    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    pub fn world(&self, node: NodeId) -> Option<Affine64> {
        self.world.get(node.index()).copied()
    }
    pub fn geometry_world(&self, node: NodeId) -> Option<Affine64> {
        let n = self.scene.nodes.get(node.index())?;
        let out = self
            .world(node)?
            .compose(n.instance.as_ref()?.geometry_to_node);
        out.finite().then_some(out)
    }

    /// Resolved weights are a view of actual instance override, mesh defaults
    /// or the format's implicit-zero semantics; no authored defaults are forged.
    pub fn morph_weights(&self, node: NodeId) -> Result<Option<&[f64]>, SceneError> {
        let at = "morph_weights";
        let instance = self
            .scene
            .nodes
            .get(node.index())
            .and_then(|n| n.instance.as_ref())
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "no mesh instance for node"))?;
        let mesh = &self.scene.meshes[instance.mesh.index()];
        Ok(instance
            .morph_weights
            .as_deref()
            .or(mesh.default_morph_weights.as_deref()))
    }

    /// Sample only the morph-weight channel of this node/clip, or the actual
    /// resolved static instance/mesh defaults if the clip has no such channel.
    /// No looping or playback state is invented. Time is bounded to the clip;
    /// keys outside their individual sampled interval hold the nearest endpoint.
    pub fn sample_morph_weights(
        &self,
        clip: ClipId,
        node: NodeId,
        time: f64,
    ) -> Result<Vec<f64>, SceneError> {
        let at = "sample_morph_weights";
        let clip = self
            .scene
            .clips
            .get(clip.index())
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "unknown clip"))?;
        check(
            time.is_finite() && time >= 0.0 && time <= clip.duration,
            ErrorKind::InvalidValue,
            at,
            "time outside clip duration",
        )?;
        let instance = self
            .scene
            .nodes
            .get(node.index())
            .and_then(|n| n.instance.as_ref())
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "no mesh instance for node"))?;
        let mesh = &self.scene.meshes[instance.mesh.index()];
        let track = clip.channels.iter().find_map(|channel| {
            if channel.node == node {
                if let ChannelValue::MorphWeights(track) = &channel.values {
                    return Some(track);
                }
            }
            None
        });
        if let Some(track) = track {
            return sample_morph_track(track, time, at);
        }
        Ok(self
            .morph_weights(node)?
            .map(<[f64]>::to_vec)
            .unwrap_or_else(|| vec![0.; mesh.morph_slots.len()]))
    }

    /// Animated morph position at a specific clip time. Only morph weights
    /// are sampled here; the caller owns the independently evaluated pose.
    pub fn morph_point_at(
        &self,
        clip: ClipId,
        node: NodeId,
        primitive: PrimitiveId,
        point: usize,
        time: f64,
    ) -> Result<[f64; 3], SceneError> {
        let weights = self.sample_morph_weights(clip, node, time)?;
        self.morph_point_impl(node, primitive, point, Some(&weights))
    }

    /// Static authored morph position in mesh geometry space, before skinning
    /// and before the node/instance transform. Absent source weights evaluate
    /// to all zero; absent target semantic is no delta.
    pub fn morph_point(
        &self,
        node: NodeId,
        primitive: PrimitiveId,
        point: usize,
    ) -> Result<[f64; 3], SceneError> {
        self.morph_point_impl(node, primitive, point, None)
    }

    fn morph_point_impl(
        &self,
        node: NodeId,
        primitive: PrimitiveId,
        point: usize,
        weights_override: Option<&[f64]>,
    ) -> Result<[f64; 3], SceneError> {
        let at = "morph_point";
        let instance = self
            .scene
            .nodes
            .get(node.index())
            .and_then(|n| n.instance.as_ref())
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "no mesh instance for node"))?;
        let mesh = &self.scene.meshes[instance.mesh.index()];
        check(
            mesh.primitives.contains(&primitive),
            ErrorKind::InvalidReference,
            at,
            "primitive not owned by instance mesh",
        )?;
        let p = &self.scene.primitives[primitive.index()];
        let mut out = *p
            .positions
            .get(point)
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "unknown position"))?;
        let weights = match weights_override {
            Some(weights) => {
                check(
                    weights.len() == mesh.morph_slots.len()
                        && weights.iter().all(|v| v.is_finite()),
                    ErrorKind::InvalidValue,
                    at,
                    "invalid sampled morph weights",
                )?;
                Some(weights)
            }
            None => self.morph_weights(node)?,
        };
        if let Some(weights) = weights {
            out = evaluate_morph_deltas(
                out,
                weights
                    .iter()
                    .zip(&p.morph_targets)
                    .map(|(&w, t)| (w, t.position_deltas.as_ref().map(|d| d[point]))),
            )
            .ok_or_else(|| err(ErrorKind::InvalidValue, at, "nonfinite morphed point"))?;
        }
        check(
            finite(out),
            ErrorKind::InvalidValue,
            at,
            "nonfinite morphed point",
        )?;
        Ok(out)
    }

    /// Evaluate one vertex in world space with exact preserved source skin mode.
    /// `node_world` supplies current world matrices by NodeId, not joint name.
    /// Default/rest and bind are distinct; callers supply the actual pose.
    /// Static mesh/instance morph position is evaluated before skinning.
    pub fn deform_point(
        &self,
        binding: BindingId,
        primitive: PrimitiveId,
        point: usize,
        node_world: &[Affine64],
    ) -> Result<[f64; 3], SceneError> {
        self.deform_point_impl(binding, primitive, point, node_world, None)
    }

    /// Evaluate animated scalar morph weights before LBS. The supplied
    /// node_world matrices are the caller's actual skeletal pose at this time;
    /// this function does not infer a skeletal animation timeline.
    pub fn deform_point_at(
        &self,
        clip: ClipId,
        binding: BindingId,
        primitive: PrimitiveId,
        point: usize,
        time: f64,
        node_world: &[Affine64],
    ) -> Result<[f64; 3], SceneError> {
        let owner = *self.binding_owners.get(binding.index()).ok_or_else(|| {
            err(
                ErrorKind::InvalidReference,
                "deform_point_at",
                "unknown binding",
            )
        })?;
        let weights = self.sample_morph_weights(clip, owner, time)?;
        self.deform_point_impl(binding, primitive, point, node_world, Some(&weights))
    }

    fn deform_point_impl(
        &self,
        binding: BindingId,
        primitive: PrimitiveId,
        point: usize,
        node_world: &[Affine64],
        weights_override: Option<&[f64]>,
    ) -> Result<[f64; 3], SceneError> {
        let at = "deform_point";
        check(
            node_world.len() == self.scene.nodes.len(),
            ErrorKind::InvalidValue,
            at,
            "pose must cover every scene node",
        )?;
        let b = self
            .scene
            .bindings
            .get(binding.index())
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "unknown binding"))?;
        let skin = &self.scene.skins[b.skin.index()];
        let owner = self.binding_owners[binding.index()];
        let point_value = self.morph_point_impl(owner, primitive, point, weights_override)?;
        let rows = b
            .influences
            .iter()
            .find(|r| r.primitive == primitive)
            .ok_or_else(|| err(ErrorKind::InvalidReference, at, "primitive not in binding"))?;
        if !b.deformation.is_linear_normalized() {
            // Nonordinary modes act in current geometry space. Use the actual
            // mesh attachment in this pose, not a bind-time fallback, and the
            // immutable authored cluster palette/order from validation.
            let instance = self.scene.nodes[owner.index()]
                .instance
                .as_ref()
                .ok_or_else(|| {
                    err(
                        ErrorKind::InvalidReference,
                        at,
                        "missing skin owner instance",
                    )
                })?;
            let model = node_world[owner.index()].compose(instance.geometry_to_node);
            let inverse = model.inverse().ok_or_else(|| {
                err(
                    ErrorKind::InvalidValue,
                    at,
                    "nonordinary skin model inverse",
                )
            })?;
            let BindEvidence::ExplicitWorld { joints, .. } = &b.evidence else {
                return Err(err(
                    ErrorKind::InconsistentBind,
                    at,
                    "nonordinary skin requires explicit source bind",
                ));
            };
            let mut row = Vec::with_capacity(rows.rows[point].len());
            for influence in &rows.rows[point] {
                let j = influence.joint_slot as usize;
                let world = node_world[skin.joints[j].index()];
                let transform = inverse.compose(world.compose(joints[j].geometry_to_bone));
                check(
                    transform.finite(),
                    ErrorKind::InvalidValue,
                    at,
                    "nonfinite nonordinary skin palette",
                )?;
                row.push(ResolvedLinearInfluence {
                    transform,
                    weight: influence.weight,
                });
            }
            let evaluated = match &b.deformation {
                SkinDeformation::LinearTotalOne => {
                    evaluate_linear_influences(LinearLinkMode::TotalOneResidual, point_value, &row)
                        .map_err(|_| err(ErrorKind::InvalidValue, at, "total-one deformation"))?
                }
                SkinDeformation::LinearAdditiveOrdered => evaluate_linear_influences(
                    LinearLinkMode::AdditiveOrdered,
                    point_value,
                    &row,
                )
                .map_err(|_| err(ErrorKind::InvalidValue, at, "ordered additive deformation"))?,
                SkinDeformation::DualQuaternionNormalized => {
                    evaluate_dual_quaternion_influences(point_value, &row).map_err(|_| {
                        err(
                            ErrorKind::InvalidValue,
                            at,
                            "dual-quaternion nonrigid or invalid palette",
                        )
                    })?
                }
                SkinDeformation::BlendedLinearDualQuaternion { weights } => {
                    let blend = weights
                        .iter()
                        .find(|w| w.primitive == primitive)
                        .and_then(|w| w.weights.get(point))
                        .copied()
                        .ok_or_else(|| {
                            err(
                                ErrorKind::InvalidReference,
                                at,
                                "missing authored DQ blend weight",
                            )
                        })?;
                    evaluate_blended_dual_quaternion(point_value, &row, blend).map_err(|_| {
                        err(
                            ErrorKind::InvalidValue,
                            at,
                            "blended DQ nonrigid or invalid palette",
                        )
                    })?
                }
                SkinDeformation::LinearNormalized => unreachable!("ordinary normalized path below"),
            };
            let result = model.transform_point(evaluated);
            check(
                finite(result),
                ErrorKind::InvalidValue,
                at,
                "nonfinite nonordinary skin result",
            )?;
            return Ok(result);
        }
        let mut out = [0.; 3];
        for influence in &rows.rows[point] {
            let j = influence.joint_slot as usize;
            let world = node_world[skin.joints[j].index()];
            check(
                world.finite(),
                ErrorKind::InvalidValue,
                at,
                "nonfinite pose joint",
            )?;
            let inverse_bind = match &b.evidence {
                BindEvidence::ExplicitWorld { joints, .. } => joints[j].geometry_to_bone,
                BindEvidence::SkinInverseBindPalette => skin
                    .inverse_bind_palette
                    .as_ref()
                    .and_then(|palette| palette.get(j))
                    .copied()
                    .ok_or_else(|| {
                        err(
                            ErrorKind::InconsistentBind,
                            at,
                            "missing source inverse-bind palette",
                        )
                    })?,
            };
            let v = world.compose(inverse_bind).transform_point(point_value);
            for i in 0..3 {
                out[i] += influence.weight * v[i];
            }
        }
        check(
            finite(out),
            ErrorKind::InvalidValue,
            at,
            "nonfinite skinned result",
        )?;
        Ok(out)
    }
}

impl Scene {
    pub fn validate(self, limits: &Limits) -> Result<ValidatedScene, SceneError> {
        use ErrorKind::*;
        let mut records = 0;
        for len in [
            self.roots.len(),
            self.nodes.len(),
            self.meshes.len(),
            self.primitives.len(),
            self.skins.len(),
            self.bindings.len(),
            self.materials.len(),
            self.textures.len(),
            self.images.len(),
            self.samplers.len(),
            self.clips.len(),
        ] {
            count(
                &mut records,
                len,
                limits.records.min(u32::MAX as usize),
                "scene.records",
            )?;
        }
        check(
            self.nodes.len() <= limits.nodes,
            LimitExceeded,
            "nodes",
            "node limit exceeded",
        )?;
        let mut u = Used::default();
        let mut text = |s: &str| count(&mut u.text, s.len(), limits.text_bytes, "text");
        text(&self.source.format)?;
        text(&self.source.version)?;
        if let Some(space) = &self.source.space {
            let [a, b, c] = [
                space.right.dimension(),
                space.up.dimension(),
                space.forward.dimension(),
            ];
            check(
                a != b
                    && b != c
                    && a != c
                    && space.unit_meters.is_finite()
                    && space.unit_meters > 0.
                    && space.frame_rate.is_none_or(rate_valid),
                InvalidValue,
                "source.space",
                "invalid source axes/units/rate",
            )?;
        }
        if let Some(id) = self.default_root_set {
            check(
                id.index() < self.roots.len(),
                InvalidReference,
                "default_root_set",
                "unknown root set",
            )?;
        }
        let mut declared_roots = BTreeSet::new();
        let mut children = vec![Vec::new(); self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            text(&n.name)?;
            if let Some(s) = &n.source_id {
                text(s)?;
            }
            let at = format!("nodes[{i}]");
            check(
                n.local.finite(),
                InvalidValue,
                &at,
                "nonfinite local affine",
            )?;
            if let Some(parent) = n.parent {
                count(&mut u.references, 1, limits.references, &at)?;
                check(
                    parent.index() < self.nodes.len(),
                    InvalidReference,
                    &at,
                    "unknown parent",
                )?;
                check(parent.index() != i, InvalidGraph, &at, "self parent")?;
                children[parent.index()].push(i);
            }
        }
        for (i, r) in self.roots.iter().enumerate() {
            text(&r.name)?;
            let at = format!("roots[{i}]");
            count(&mut u.references, r.roots.len(), limits.references, &at)?;
            let mut local = BTreeSet::new();
            for node in &r.roots {
                let n = self
                    .nodes
                    .get(node.index())
                    .ok_or_else(|| err(InvalidReference, &at, "unknown root node"))?;
                check(
                    n.parent.is_none() && local.insert(*node),
                    InvalidGraph,
                    &at,
                    "duplicate or non-root node",
                )?;
                declared_roots.insert(node.index());
            }
        }
        let mut worlds = vec![Affine64::IDENTITY; self.nodes.len()];
        let mut queue = VecDeque::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if n.parent.is_none() {
                check(
                    declared_roots.contains(&i),
                    InvalidGraph,
                    format!("nodes[{i}]"),
                    "undeclared root node",
                )?;
                worlds[i] = n.local;
                queue.push_back((i, 1usize));
            }
        }
        let mut visited = 0;
        while let Some((i, depth)) = queue.pop_front() {
            check(
                depth <= limits.node_depth,
                LimitExceeded,
                format!("nodes[{i}]"),
                "node depth exceeded",
            )?;
            visited += 1;
            for &child in &children[i] {
                worlds[child] = worlds[i].compose(self.nodes[child].local);
                check(
                    worlds[child].finite(),
                    InvalidValue,
                    format!("nodes[{child}]"),
                    "nonfinite world affine",
                )?;
                queue.push_back((child, depth + 1));
            }
        }
        check(
            visited == self.nodes.len(),
            InvalidGraph,
            "nodes",
            "cycle or unreachable parent chain",
        )?;

        let mut primitive_owner = vec![false; self.primitives.len()];
        for (i, m) in self.meshes.iter().enumerate() {
            text(&m.name)?;
            let at = format!("meshes[{i}]");
            check(
                !m.primitives.is_empty(),
                InvalidValue,
                &at,
                "mesh without primitives",
            )?;
            count(
                &mut u.references,
                m.primitives.len(),
                limits.references,
                &at,
            )?;
            count(
                &mut u.morph_targets,
                m.morph_slots.len(),
                limits.morph_targets,
                &at,
            )?;
            for slot in &m.morph_slots {
                if let Some(name) = &slot.name {
                    text(name)?;
                }
            }
            validate_morph_weights(
                &m.default_morph_weights,
                m.morph_slots.len(),
                &mut u.morph_values,
                limits,
                &at,
            )?;
            for p in &m.primitives {
                let owner = primitive_owner
                    .get_mut(p.index())
                    .ok_or_else(|| err(InvalidReference, &at, "unknown primitive"))?;
                check(
                    !*owner,
                    InvalidGraph,
                    &at,
                    "primitive has multiple mesh owners",
                )?;
                *owner = true;
                check(
                    self.primitives[p.index()].morph_targets.len() == m.morph_slots.len(),
                    InvalidValue,
                    &at,
                    "primitive morph target count differs from mesh slot count",
                )?;
            }
        }
        check(
            primitive_owner.iter().all(|v| *v),
            InvalidGraph,
            "primitives",
            "primitive without mesh owner",
        )?;
        for (i, p) in self.primitives.iter().enumerate() {
            let at = format!("primitives[{i}]");
            count(&mut u.positions, p.positions.len(), limits.positions, &at)?;
            count(
                &mut u.corners,
                p.corner_to_position.len(),
                limits.corners,
                &at,
            )?;
            count(&mut u.triangles, p.triangles.len(), limits.triangles, &at)?;
            check(
                !p.positions.is_empty()
                    && !p.corner_to_position.is_empty()
                    && !p.triangles.is_empty(),
                InvalidValue,
                &at,
                "empty geometry",
            )?;
            check(
                p.positions.iter().all(|p| finite(*p)),
                InvalidValue,
                &at,
                "nonfinite position",
            )?;
            check(
                p.corner_to_position
                    .iter()
                    .all(|v| (*v as usize) < p.positions.len()),
                InvalidReference,
                &at,
                "unknown corner position",
            )?;
            check(
                p.triangles
                    .iter()
                    .flatten()
                    .all(|v| (*v as usize) < p.corner_to_position.len()),
                InvalidReference,
                &at,
                "unknown triangle corner",
            )?;
            validate_attribute(
                &p.corner_normals,
                p.corner_to_position.len(),
                &mut u.attributes,
                limits,
                &at,
            )?;
            validate_attribute(
                &p.corner_tangents,
                p.corner_to_position.len(),
                &mut u.attributes,
                limits,
                &at,
            )?;
            count(
                &mut u.morph_targets,
                p.morph_targets.len(),
                limits.morph_targets,
                &at,
            )?;
            for target in &p.morph_targets {
                // Source supports omitted semantics; a target must nevertheless
                // contain at least one actual delta stream. All-zero is valid.
                check(
                    target.position_deltas.is_some()
                        || target.corner_normal_deltas.is_some()
                        || target.corner_tangent_deltas.is_some(),
                    InvalidValue,
                    &at,
                    "empty morph target",
                )?;
                check(
                    target.corner_normal_deltas.is_none() || p.corner_normals.is_some(),
                    InvalidValue,
                    &at,
                    "normal morph requires base normals",
                )?;
                check(
                    target.corner_tangent_deltas.is_none() || p.corner_tangents.is_some(),
                    InvalidValue,
                    &at,
                    "tangent morph requires base tangents",
                )?;
                validate_morph_deltas(
                    &target.position_deltas,
                    p.positions.len(),
                    &mut u.morph_values,
                    limits,
                    &at,
                )?;
                validate_morph_deltas(
                    &target.corner_normal_deltas,
                    p.corner_to_position.len(),
                    &mut u.morph_values,
                    limits,
                    &at,
                )?;
                validate_morph_deltas(
                    &target.corner_tangent_deltas,
                    p.corner_to_position.len(),
                    &mut u.morph_values,
                    limits,
                    &at,
                )?;
            }
            let mut color_ids = BTreeSet::new();
            count(
                &mut u.references,
                p.color_sets.len(),
                limits.references,
                &at,
            )?;
            for colors in &p.color_sets {
                text(&colors.name)?;
                count(
                    &mut u.attributes,
                    colors.corners.len(),
                    limits.attribute_values,
                    &at,
                )?;
                check(
                    color_ids.insert(colors.set)
                        && colors.corners.len() == p.corner_to_position.len()
                        && colors.corners.iter().all(|color| {
                            finite(*color)
                                && (colors.components == ColorComponents::Rgba || color[3] == 1.0)
                        }),
                    InvalidValue,
                    &at,
                    "invalid or duplicate color set",
                )?;
            }
            let mut uv_ids = BTreeSet::new();
            count(&mut u.references, p.uv_sets.len(), limits.references, &at)?;
            for uv in &p.uv_sets {
                text(&uv.name)?;
                count(
                    &mut u.attributes,
                    uv.corners.len(),
                    limits.attribute_values,
                    &at,
                )?;
                check(
                    uv_ids.insert(uv.set)
                        && uv.corners.len() == p.corner_to_position.len()
                        && uv.corners.iter().all(|uv| finite(*uv)),
                    InvalidValue,
                    &at,
                    "invalid or duplicate UV set",
                )?;
            }
            if let Some(id) = p.material {
                let mat = self
                    .materials
                    .get(id.index())
                    .ok_or_else(|| err(InvalidReference, &at, "unknown material"))?;
                check(
                    mat.textures.len() <= 11,
                    InvalidValue,
                    &at,
                    "too many distinct material texture roles",
                )?;
                for binding in &mat.textures {
                    check(
                        uv_ids.contains(&binding.uv_set),
                        InvalidReference,
                        &at,
                        "material texture references missing UV set",
                    )?;
                }
            }
        }
        for (i, skin) in self.skins.iter().enumerate() {
            text(&skin.name)?;
            let at = format!("skins[{i}]");
            check(!skin.joints.is_empty(), InvalidValue, &at, "empty skin")?;
            count(&mut u.references, skin.joints.len(), limits.references, &at)?;
            if let Some(palette) = &skin.inverse_bind_palette {
                count(&mut u.references, palette.len(), limits.references, &at)?;
                check(
                    palette.len() == skin.joints.len()
                        && palette.iter().all(|matrix| matrix.inverse().is_some()),
                    InvalidValue,
                    &at,
                    "source inverse-bind palette must cover all joints with nonsingular finite matrices",
                )?;
            }
            let mut unique = BTreeSet::new();
            if let Some(root) = skin.skeleton_root {
                check(
                    root.index() < self.nodes.len(),
                    InvalidReference,
                    &at,
                    "unknown skeleton root",
                )?;
            }
            for joint in &skin.joints {
                check(
                    joint.index() < self.nodes.len(),
                    InvalidReference,
                    &at,
                    "unknown joint node",
                )?;
                check(
                    unique.insert(*joint),
                    InvalidGraph,
                    &at,
                    "duplicate joint node",
                )?;
                if let Some(root) = skin.skeleton_root {
                    let mut cursor = Some(*joint);
                    while let Some(node) = cursor {
                        if node == root {
                            break;
                        }
                        cursor = self.nodes[node.index()].parent;
                    }
                    check(
                        cursor == Some(root),
                        InvalidGraph,
                        &at,
                        "skeleton root is not joint ancestor",
                    )?;
                }
            }
        }
        let mut binding_owner = vec![None; self.bindings.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            let Some(instance) = &n.instance else {
                continue;
            };
            let at = format!("nodes[{i}].instance");
            check(
                instance.mesh.index() < self.meshes.len(),
                InvalidReference,
                &at,
                "unknown mesh",
            )?;
            check(
                instance.geometry_to_node.finite()
                    && worlds[i].compose(instance.geometry_to_node).finite(),
                InvalidValue,
                &at,
                "nonfinite geometry transform",
            )?;
            validate_morph_weights(
                &instance.morph_weights,
                self.meshes[instance.mesh.index()].morph_slots.len(),
                &mut u.morph_values,
                limits,
                &at,
            )?;
            if let Some(id) = instance.binding {
                let b = self
                    .bindings
                    .get(id.index())
                    .ok_or_else(|| err(InvalidReference, &at, "unknown binding"))?;
                check(
                    binding_owner[id.index()].is_none() && b.mesh == instance.mesh,
                    InvalidGraph,
                    &at,
                    "binding must belong to exactly this mesh instance",
                )?;
                binding_owner[id.index()] = Some(NodeId::new(i as u32));
            }
        }
        check(
            binding_owner.iter().all(Option::is_some),
            InvalidGraph,
            "bindings",
            "binding without mesh instance",
        )?;
        for (i, b) in self.bindings.iter().enumerate() {
            let at = format!("bindings[{i}]");
            let skin = self
                .skins
                .get(b.skin.index())
                .ok_or_else(|| err(InvalidReference, &at, "unknown binding skin"))?;
            let mesh = self
                .meshes
                .get(b.mesh.index())
                .ok_or_else(|| err(InvalidReference, &at, "unknown binding mesh"))?;
            match &b.evidence {
                BindEvidence::ExplicitWorld {
                    mesh_bind_world,
                    joints,
                } => {
                    check(
                        joints.len() == skin.joints.len() && mesh_bind_world.inverse().is_some(),
                        InvalidValue,
                        &at,
                        "invalid bind palette length or mesh bind",
                    )?;
                    count(&mut u.references, joints.len(), limits.references, &at)?;
                    for (slot, joint) in joints.iter().enumerate() {
                        check(
                            joint.bone_bind_world.inverse().is_some()
                                && joint.geometry_to_bone.inverse().is_some(),
                            InvalidValue,
                            &at,
                            "singular/nonfinite joint bind",
                        )?;
                        check(
                            joint
                                .bone_bind_world
                                .compose(joint.geometry_to_bone)
                                .max_abs_difference(*mesh_bind_world)
                                <= 1e-6,
                            InconsistentBind,
                            &at,
                            "bone bind * geometry-to-bone differs from mesh bind",
                        )?;
                        if let Some(palette) = &skin.inverse_bind_palette {
                            check(
                                joint.geometry_to_bone == palette[slot],
                                InconsistentBind,
                                &at,
                                "instance inverse bind differs from the exact authored skin palette",
                            )?;
                        }
                    }
                }
                BindEvidence::SkinInverseBindPalette => {
                    check(
                        skin.inverse_bind_palette.is_some(),
                        InconsistentBind,
                        &at,
                        "binding requires actual authored skin inverse-bind palette",
                    )?;
                }
            }
            check(
                b.influences.len() == mesh.primitives.len(),
                InvalidGraph,
                &at,
                "missing or extra primitive influences",
            )?;
            let allowed: BTreeSet<_> = mesh.primitives.iter().copied().collect();
            if let SkinDeformation::BlendedLinearDualQuaternion { weights } = &b.deformation {
                let mut seen = BTreeSet::new();
                check(
                    weights.len() == allowed.len(),
                    InvalidGraph,
                    &at,
                    "missing or extra DQ blend primitive weights",
                )?;
                for w in weights {
                    check(
                        allowed.contains(&w.primitive) && seen.insert(w.primitive),
                        InvalidReference,
                        &at,
                        "unknown/duplicate DQ blend primitive",
                    )?;
                    let p = &self.primitives[w.primitive.index()];
                    check(
                        w.weights.len() == p.positions.len() && w.weights.iter().all(|v| unit(*v)),
                        InvalidValue,
                        &at,
                        "invalid DQ blend weight domain/extent",
                    )?;
                    count(&mut u.rows, w.weights.len(), limits.influence_rows, &at)?;
                }
            }
            if !b.deformation.is_linear_normalized() {
                check(
                    matches!(b.evidence, BindEvidence::ExplicitWorld { .. }),
                    InconsistentBind,
                    &at,
                    "nonordinary skin requires explicit source world bind evidence",
                )?;
            }
            let mut unique = BTreeSet::new();
            for primitive in &b.influences {
                check(
                    allowed.contains(&primitive.primitive) && unique.insert(primitive.primitive),
                    InvalidReference,
                    &at,
                    "unknown/duplicate influenced primitive",
                )?;
                let p = &self.primitives[primitive.primitive.index()];
                check(
                    primitive.rows.len() == p.positions.len(),
                    InvalidValue,
                    &at,
                    "influence rows must cover positions",
                )?;
                count(
                    &mut u.rows,
                    primitive.rows.len(),
                    limits.influence_rows,
                    &at,
                )?;
                for row in &primitive.rows {
                    count(&mut u.influences, row.len(), limits.influences, &at)?;
                    let mut seen = BTreeSet::new();
                    let mut sum = 0.;
                    for entry in row {
                        check(
                            (entry.joint_slot as usize) < skin.joints.len(),
                            InvalidReference,
                            &at,
                            "influence references unknown joint slot",
                        )?;
                        check(
                            entry.weight.is_finite()
                                && entry.weight >= 0.
                                && seen.insert(entry.joint_slot),
                            InvalidValue,
                            &at,
                            "negative/nonfinite or duplicate influence",
                        )?;
                        sum += entry.weight;
                    }
                    match &b.deformation {
                        SkinDeformation::LinearNormalized
                        | SkinDeformation::DualQuaternionNormalized
                        | SkinDeformation::BlendedLinearDualQuaternion { .. } => check(
                            (sum - 1.).abs() <= 1e-6,
                            InvalidValue,
                            &at,
                            "normalized skin weights must sum to one",
                        )?,
                        SkinDeformation::LinearTotalOne => check(
                            sum.is_finite() && sum <= 1.,
                            InvalidValue,
                            &at,
                            "total-one residual weight sum exceeds one",
                        )?,
                        SkinDeformation::LinearAdditiveOrdered => {
                            check(
                                sum.is_finite(),
                                InvalidValue,
                                &at,
                                "nonfinite additive weight sum",
                            )?;
                            check(
                                row.windows(2)
                                    .all(|pair| pair[0].joint_slot < pair[1].joint_slot),
                                InvalidValue,
                                &at,
                                "additive influences must retain source cluster order",
                            )?;
                        }
                    }
                }
            }
        }
        for (i, mat) in self.materials.iter().enumerate() {
            text(&mat.name)?;
            let at = format!("materials[{i}]");
            let valid = match mat.model {
                MaterialModel::Pbr {
                    base,
                    metallic,
                    roughness,
                    emissive,
                } => {
                    base.iter().all(|v| unit(*v))
                        && unit(metallic)
                        && unit(roughness)
                        && nonnegative(emissive)
                }
                MaterialModel::Phong {
                    diffuse,
                    specular,
                    shininess,
                    emissive,
                } => {
                    nonnegative(diffuse)
                        && unit(diffuse[3])
                        && nonnegative(specular)
                        && shininess.is_finite()
                        && shininess >= 0.
                        && nonnegative(emissive)
                }
            };
            check(
                valid
                    && match mat.alpha {
                        AlphaMode::Mask { cutoff } => unit(cutoff),
                        _ => true,
                    },
                InvalidValue,
                &at,
                "invalid material factors",
            )?;
            validate_gltf_material(mat, &at)?;
            let mut roles = BTreeSet::new();
            count(
                &mut u.references,
                mat.textures.len(),
                limits.references,
                &at,
            )?;
            for b in &mat.textures {
                check(
                    b.texture.index() < self.textures.len(),
                    InvalidReference,
                    &at,
                    "unknown texture",
                )?;
                check(
                    roles.insert(b.role) && b.effective_uv_transform().is_ok(),
                    InvalidValue,
                    &at,
                    "duplicate texture role or invalid UV transform",
                )?;
            }
        }
        for (i, t) in self.textures.iter().enumerate() {
            text(&t.name)?;
            check(
                t.image.index() < self.images.len()
                    && t.sampler.is_none_or(|id| id.index() < self.samplers.len()),
                InvalidReference,
                format!("textures[{i}]"),
                "unknown image/sampler",
            )?;
        }
        for (i, image) in self.images.iter().enumerate() {
            text(&image.name)?;
            let at = format!("images[{i}]");
            check(
                !image.encoded.is_empty(),
                InvalidValue,
                &at,
                "empty encoded image",
            )?;
            count(
                &mut u.encoded,
                image.encoded.len(),
                limits.encoded_bytes,
                &at,
            )?;
            if let Some([w, h]) = image.dimensions {
                check(w > 0 && h > 0, InvalidValue, &at, "zero image dimension")?;
                let pixels = (w as usize)
                    .checked_mul(h as usize)
                    .ok_or_else(|| err(LimitExceeded, &at, "image pixel count overflow"))?;
                count(&mut u.pixels, pixels, limits.image_pixels, &at)?;
            }
        }
        for (i, clip) in self.clips.iter().enumerate() {
            text(&clip.name)?;
            let at = format!("clips[{i}]");
            check(
                clip.duration.is_finite() && clip.duration >= 0.,
                InvalidValue,
                &at,
                "invalid clip duration",
            )?;
            if let ClipProvenance::Baked {
                source_take,
                sample_rate,
            } = &clip.provenance
            {
                text(source_take)?;
                check(
                    sample_rate.is_none_or(rate_valid),
                    InvalidValue,
                    &at,
                    "invalid bake sample rate",
                )?;
            }
            let mut unique = BTreeSet::new();
            count(
                &mut u.references,
                clip.channels.len(),
                limits.references,
                &at,
            )?;
            for ch in &clip.channels {
                check(
                    ch.node.index() < self.nodes.len(),
                    InvalidReference,
                    &at,
                    "unknown animated node",
                )?;
                check(
                    unique.insert((ch.node, ch.values.kind())),
                    InvalidGraph,
                    &at,
                    "duplicate node/property channel",
                )?;
                match &ch.values {
                    ChannelValue::Translation(t) | ChannelValue::Scale(t) => {
                        validate_track(t, clip.duration, &mut u.keys, limits, false, &at)?
                    }
                    ChannelValue::Rotation(t) => {
                        validate_track(t, clip.duration, &mut u.keys, limits, true, &at)?
                    }
                    ChannelValue::MorphWeights(track) => {
                        let node = &self.nodes[ch.node.index()];
                        let instance = node.instance.as_ref().ok_or_else(|| {
                            err(
                                InvalidReference,
                                &at,
                                "morph track target must own a mesh instance",
                            )
                        })?;
                        let width = self.meshes[instance.mesh.index()].morph_slots.len();
                        validate_morph_track(
                            track,
                            width,
                            clip.duration,
                            &mut u.keys,
                            &mut u.morph_values,
                            limits,
                            &at,
                        )?;
                    }
                }
            }
        }
        Ok(ValidatedScene {
            scene: self,
            world: worlds,
            binding_owners: binding_owner.into_iter().flatten().collect(),
        })
    }
}
fn validate_morph_track(
    track: &MorphTrack,
    width: usize,
    duration: f64,
    key_count: &mut usize,
    value_count: &mut usize,
    limits: &Limits,
    at: &str,
) -> Result<(), SceneError> {
    count(key_count, track.keys.len(), limits.animation_keys, at)?;
    check(
        width > 0 && !track.keys.is_empty(),
        ErrorKind::InvalidValue,
        at,
        "morph track requires a nonempty target slot vector and keys",
    )?;
    let mut previous = None;
    for key in &track.keys {
        check(
            key.time.is_finite()
                && key.time >= 0.
                && key.time <= duration
                && previous.is_none_or(|t| key.time > t),
            ErrorKind::InvalidValue,
            at,
            "invalid morph key time",
        )?;
        previous = Some(key.time);
        count(value_count, key.weights.len(), limits.morph_values, at)?;
        let valid = |v: &[f64]| v.len() == width && v.iter().all(|x| x.is_finite());
        check(
            valid(&key.weights),
            ErrorKind::InvalidValue,
            at,
            "invalid morph key scalar width or value",
        )?;
        if track.interpolation == Interpolation::CubicSpline {
            let (Some(input), Some(output)) = (&key.in_tangent, &key.out_tangent) else {
                return Err(err(
                    ErrorKind::InvalidValue,
                    at,
                    "missing cubic morph tangents",
                ));
            };
            count(value_count, input.len(), limits.morph_values, at)?;
            count(value_count, output.len(), limits.morph_values, at)?;
            check(
                valid(input) && valid(output),
                ErrorKind::InvalidValue,
                at,
                "invalid cubic morph tangent width or value",
            )?;
        } else {
            check(
                key.in_tangent.is_none() && key.out_tangent.is_none(),
                ErrorKind::InvalidValue,
                at,
                "noncubic morph key contains tangents",
            )?;
        }
    }
    Ok(())
}

fn sample_morph_track(track: &MorphTrack, time: f64, at: &str) -> Result<Vec<f64>, SceneError> {
    let keys = &track.keys;
    let next = keys.partition_point(|key| key.time <= time);
    if next == 0 {
        return Ok(keys[0].weights.clone());
    }
    let left = &keys[next - 1];
    if next == keys.len() || time == left.time || track.interpolation == Interpolation::Step {
        return Ok(left.weights.clone());
    }
    let right = &keys[next];
    let dt = right.time - left.time;
    let u = (time - left.time) / dt;
    let values = match track.interpolation {
        Interpolation::Step => left.weights.clone(),
        Interpolation::Linear => left
            .weights
            .iter()
            .zip(&right.weights)
            .map(|(a, b)| a * (1. - u) + b * u)
            .collect(),
        Interpolation::CubicSpline => {
            let out = left.out_tangent.as_ref().ok_or_else(|| {
                err(
                    ErrorKind::InvalidValue,
                    at,
                    "missing outgoing morph tangent",
                )
            })?;
            let input = right.in_tangent.as_ref().ok_or_else(|| {
                err(
                    ErrorKind::InvalidValue,
                    at,
                    "missing incoming morph tangent",
                )
            })?;
            let u2 = u * u;
            let u3 = u2 * u;
            let h00 = 2. * u3 - 3. * u2 + 1.;
            let h10 = u3 - 2. * u2 + u;
            let h01 = -2. * u3 + 3. * u2;
            let h11 = u3 - u2;
            left.weights
                .iter()
                .zip(&right.weights)
                .zip(out)
                .zip(input)
                .map(|(((a, b), m0), m1)| h00 * a + h10 * dt * m0 + h01 * b + h11 * dt * m1)
                .collect()
        }
    };
    check(
        values.iter().all(|x| x.is_finite()),
        ErrorKind::InvalidValue,
        at,
        "nonfinite sampled morph weights",
    )?;
    Ok(values)
}

fn validate_morph_weights(
    weights: &Option<Vec<f64>>,
    slots: usize,
    used: &mut usize,
    limits: &Limits,
    at: &str,
) -> Result<(), SceneError> {
    if let Some(weights) = weights {
        count(used, weights.len(), limits.morph_values, at)?;
        check(
            slots > 0 && weights.len() == slots && weights.iter().all(|v| v.is_finite()),
            ErrorKind::InvalidValue,
            at,
            "invalid explicit morph weight count or value",
        )?;
    }
    Ok(())
}
fn validate_morph_deltas(
    values: &Option<Vec<[f64; 3]>>,
    count_expected: usize,
    used: &mut usize,
    limits: &Limits,
    at: &str,
) -> Result<(), SceneError> {
    if let Some(values) = values {
        count(used, values.len(), limits.morph_values, at)?;
        check(
            values.len() == count_expected && values.iter().all(|v| finite(*v)),
            ErrorKind::InvalidValue,
            at,
            "invalid morph delta count or value",
        )?;
    }
    Ok(())
}

/// New dialect-specific roles require matching extension evidence. Other
/// material dialects keep their existing generic texture behavior.
fn validate_gltf_material(mat: &Material, at: &str) -> Result<(), SceneError> {
    let gltf_roles = |role: TextureRole| {
        matches!(
            role,
            TextureRole::SpecularStrength
                | TextureRole::SpecularColor
                | TextureRole::Clearcoat
                | TextureRole::ClearcoatRoughness
                | TextureRole::ClearcoatNormal
        )
    };
    let Some(properties) = &mat.gltf else {
        return check(
            !mat.textures.iter().any(|b| gltf_roles(b.role)),
            ErrorKind::InvalidValue,
            at,
            "glTF-specific texture roles require matching glTF metadata",
        );
    };
    check(
        matches!(mat.model, MaterialModel::Pbr { .. }),
        ErrorKind::InvalidValue,
        at,
        "glTF material properties require the PBR material model",
    )?;
    let has_role = |role| mat.textures.iter().any(|binding| binding.role == role);
    check(
        properties
            .ior
            .is_none_or(|v| v.is_finite() && (v == 0.0 || v >= 1.0))
            && properties
                .normal_scale
                .is_none_or(|v| v.is_finite() && has_role(TextureRole::Normal))
            && properties
                .occlusion_strength
                .is_none_or(|v| unit(v) && has_role(TextureRole::Occlusion)),
        ErrorKind::InvalidValue,
        at,
        "invalid glTF IOR, normal scale, or occlusion strength",
    )?;
    if let Some(specular) = &properties.specular {
        check(
            specular.factor.is_none_or(unit) && specular.color_factor.is_none_or(nonnegative),
            ErrorKind::InvalidValue,
            at,
            "invalid glTF specular factors",
        )?;
    }
    if let Some(clearcoat) = &properties.clearcoat {
        check(
            clearcoat.factor.is_none_or(unit)
                && clearcoat.roughness_factor.is_none_or(unit)
                && clearcoat
                    .normal_scale
                    .is_none_or(|v| v.is_finite() && has_role(TextureRole::ClearcoatNormal)),
            ErrorKind::InvalidValue,
            at,
            "invalid glTF clearcoat factors",
        )?;
    }
    for binding in &mat.textures {
        let expected = match binding.role {
            TextureRole::BaseColor | TextureRole::Emissive => Some(ColorSpace::Srgb),
            TextureRole::Normal | TextureRole::MetallicRoughness | TextureRole::Occlusion => {
                Some(ColorSpace::Linear)
            }
            TextureRole::SpecularStrength if properties.specular.is_some() => {
                Some(ColorSpace::Linear)
            }
            TextureRole::SpecularColor if properties.specular.is_some() => Some(ColorSpace::Srgb),
            TextureRole::Clearcoat
            | TextureRole::ClearcoatRoughness
            | TextureRole::ClearcoatNormal
                if properties.clearcoat.is_some() =>
            {
                Some(ColorSpace::Linear)
            }
            _ => None,
        };
        check(
            expected == Some(binding.color_space),
            ErrorKind::InvalidValue,
            at,
            "glTF texture role, extension, or color space mismatch",
        )?;
    }
    Ok(())
}

fn validate_attribute<const N: usize>(
    v: &Option<Vec<[f64; N]>>,
    len: usize,
    used: &mut usize,
    limits: &Limits,
    at: &str,
) -> Result<(), SceneError> {
    if let Some(v) = v {
        count(used, v.len(), limits.attribute_values, at)?;
        check(
            v.len() == len && v.iter().all(|v| finite(*v)),
            ErrorKind::InvalidValue,
            at,
            "invalid corner attribute length or value",
        )?;
    }
    Ok(())
}
fn validate_track<const N: usize>(
    t: &Track<N>,
    duration: f64,
    used: &mut usize,
    limits: &Limits,
    quaternion: bool,
    at: &str,
) -> Result<(), SceneError> {
    count(used, t.keys.len(), limits.animation_keys, at)?;
    check(
        !t.keys.is_empty(),
        ErrorKind::InvalidValue,
        at,
        "empty animation channel",
    )?;
    let mut previous = None;
    for key in &t.keys {
        check(
            key.time.is_finite()
                && key.time >= 0.
                && key.time <= duration
                && previous.is_none_or(|p| key.time > p)
                && finite(key.value),
            ErrorKind::InvalidValue,
            at,
            "invalid key time or value",
        )?;
        previous = Some(key.time);
        if quaternion {
            let norm = key.value.iter().map(|x| x * x).sum::<f64>();
            check(
                (norm - 1.).abs() <= 1e-4,
                ErrorKind::InvalidValue,
                at,
                "quaternion is not normalized",
            )?;
        }
        let valid = match t.interpolation {
            Interpolation::CubicSpline => {
                key.in_tangent.is_some_and(finite) && key.out_tangent.is_some_and(finite)
            }
            _ => key.in_tangent.is_none() && key.out_tangent.is_none(),
        };
        check(
            valid,
            ErrorKind::InvalidValue,
            at,
            "tangents do not match interpolation",
        )?;
    }
    Ok(())
}
