//! Explicit direction reference conventions. These are CPU diagnostics, not
//! GPU passes or a new format authority. See direction qualification report.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionConvention {
    /// Geometric affine normal (inverse transpose) and tangent (linear map).
    /// Only unskinned instances: a position LBS contract does not establish a
    /// universal inverse-transpose skin normal convention.
    GeometricAffine,
    /// The actual pinned Three.js GLTFLoader + attached bind mode and vertex
    /// normal shader. World-space analogue for a rigid camera, before facing
    /// and fragment interpolation. Never inferred for other formats/bind modes.
    ThreeGltfAttached,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionFrame {
    pub normal: [f64; 3],
    pub tangent: Option<[f64; 3]>,
    /// Original authored tangent.w. Morph targets add XYZ only.
    pub source_handedness: Option<f64>,
    pub bitangent: Option<[f64; 3]>,
}
type V3 = [f64; 3];
fn normalized(v: V3, loc: Location) -> Result<V3> {
    // Scale first to avoid overflow/underflow in length computation.
    let m = v.into_iter().map(f64::abs).fold(0., f64::max);
    if !v.iter().all(|v| v.is_finite()) || m == 0. {
        return Err(loc.err(ErrorKind::InvalidDirection, "zero or nonfinite direction"));
    }
    let v = v.map(|v| v / m);
    let len = v.iter().map(|v| v * v).sum::<f64>().sqrt();
    Ok(v.map(|v| v / len))
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V3, b: V3) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn transpose_vector(a: Affine64, v: V3) -> V3 {
    std::array::from_fn(|c| dot([a.0[c * 3], a.0[c * 3 + 1], a.0[c * 3 + 2]], v))
}
fn add_delta(mut v: V3, delta: V3, weight: f64) -> V3 {
    for i in 0..3 {
        v[i] += weight * delta[i];
    }
    v
}
fn normal_transform(a: Affine64, v: V3, loc: Location) -> Result<V3> {
    let inv = a
        .inverse()
        .ok_or_else(|| loc.err(ErrorKind::InvalidDirection, "singular normal transform"))?;
    Ok(transpose_vector(inv, v))
}
fn orientation(a: Affine64, loc: Location) -> Result<f64> {
    // The affine inverse already checks determinant; repeat only to obtain sign.
    let cols: [V3; 3] = std::array::from_fn(|c| [a.0[c * 3], a.0[c * 3 + 1], a.0[c * 3 + 2]]);
    let det = dot(cols[0], cross(cols[1], cols[2]));
    if det == 0. || !det.is_finite() {
        return Err(loc.err(ErrorKind::InvalidDirection, "singular orientation"));
    }
    Ok(det.signum())
}
impl DrawPlan<'_> {
    /// Evaluate source corner normal and optional tangent at an explicit pose.
    /// Relative morph direction deltas are applied before transformation;
    /// translational components never influence directions. For known Three
    /// attached glTF semantics, reproduce bindMatrixInverse * weighted bones
    /// before model normalMatrix, even under nonuniform owner scale. This is
    /// intentionally NOT inverse transpose of the blended skin matrix.
    pub fn direction(
        &self,
        batch_index: usize,
        vertex_index: usize,
        pose: &[Affine64],
        motion: Option<(ClipId, f64)>,
        convention: DirectionConvention,
    ) -> Result<DirectionFrame> {
        let loc = Location::default();
        let b = self
            .batches
            .get(batch_index)
            .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "unknown batch"))?;
        let loc = Location {
            node: Some(b.node),
            primitive: Some(b.primitive),
        };
        let vertex = b
            .vertices
            .get(vertex_index)
            .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "unknown vertex"))?;
        let s = self.source.scene();
        if pose.len() != s.nodes.len() {
            return Err(loc.err(ErrorKind::InvalidPose, "pose must cover every scene node"));
        }
        let instance = s.nodes[b.node.index()]
            .instance
            .as_ref()
            .expect("validated instance");
        if convention == DirectionConvention::GeometricAffine && b.binding.is_some() {
            return Err(loc.err(
                ErrorKind::UnsupportedDirection,
                "generic LBS direction convention not established",
            ));
        }
        if b.binding
            .is_some_and(|id| !s.bindings[id.index()].deformation.is_linear_normalized())
        {
            return Err(loc.err(
                ErrorKind::UnsupportedDirection,
                "nonordinary skin direction convention not yet qualified",
            ));
        }
        if convention == DirectionConvention::ThreeGltfAttached
            && (s.source.format != "glTF"
                || s.source.version != "2.0"
                || instance.geometry_to_node != Affine64::IDENTITY
                || b.binding.is_some_and(|id| {
                    !matches!(
                        s.bindings[id.index()].evidence,
                        BindEvidence::SkinInverseBindPalette
                    )
                }))
        {
            return Err(loc.err(
                ErrorKind::UnsupportedDirection,
                "Three attached glTF bind evidence required",
            ));
        }
        if convention == DirectionConvention::ThreeGltfAttached && vertex.influences.len() > 4 {
            return Err(loc.err(
                ErrorKind::UnsupportedDirection,
                "Three shader only evaluates four skin lanes",
            ));
        }
        let mut normal = vertex
            .normal
            .ok_or_else(|| loc.err(ErrorKind::MissingNormal, "corner normal required"))?
            .map(f64::from);
        let mut tangent = vertex
            .tangent
            .map(|t| [f64::from(t[0]), f64::from(t[1]), f64::from(t[2])]);
        let handedness = vertex.tangent.map(|t| f64::from(t[3]));
        if handedness.is_some_and(|w| w != 1. && w != -1.) {
            return Err(loc.err(
                ErrorKind::InvalidDirection,
                "tangent handedness must be +1 or -1",
            ));
        }
        let p = &s.primitives[b.primitive.index()];
        let c = vertex.corner as usize;
        let sampled;
        let weights = match motion {
            Some((clip, time)) => {
                sampled = self
                    .source
                    .sample_morph_weights(clip, b.node, time)
                    .map_err(|_| loc.err(ErrorKind::InvalidPose, "invalid morph sample"))?;
                Some(sampled.as_slice())
            }
            None => self
                .source
                .morph_weights(b.node)
                .map_err(|_| loc.err(ErrorKind::InvalidPose, "invalid morph defaults"))?,
        };
        let has_normal_morph = p
            .morph_targets
            .iter()
            .any(|t| t.corner_normal_deltas.is_some());
        if let Some(weights) = weights {
            for (&w, target) in weights.iter().zip(&p.morph_targets) {
                let w = f64::from(narrow([w], loc)?[0]);
                if w == 0. {
                    continue;
                }
                // Pinned GLTFLoader has no morph tangent stream support. Its
                // mixed normal-target fallback substitutes base normal, not
                // absent relative delta. Refuse rather than emulate that bug.
                if convention == DirectionConvention::ThreeGltfAttached {
                    if target.corner_tangent_deltas.is_some() {
                        return Err(loc.err(
                            ErrorKind::UnsupportedDirection,
                            "pinned Three loader omits tangent morph streams",
                        ));
                    }
                    if has_normal_morph && target.corner_normal_deltas.is_none() {
                        return Err(loc.err(ErrorKind::UnsupportedDirection,"pinned Three loader substitutes base for missing relative normal delta"));
                    }
                }
                if let Some(d) = &target.corner_normal_deltas {
                    normal = add_delta(normal, narrow(d[c], loc)?.map(f64::from), w);
                }
                if let Some(d) = &target.corner_tangent_deltas {
                    let t = tangent.ok_or_else(|| {
                        loc.err(ErrorKind::InvalidDirection, "missing base tangent")
                    })?;
                    tangent = Some(add_delta(t, narrow(d[c], loc)?.map(f64::from), w));
                }
            }
        }
        narrow(normal, loc)?;
        if let Some(t) = tangent {
            narrow(t, loc)?;
        }
        let model = pose[b.node.index()].compose(instance.geometry_to_node);
        narrow(model.0, loc)?;
        let sign;
        if b.binding.is_some() {
            // Three GLTFLoader calls mesh.bind(skeleton, identity).
            // Attached SkinnedMesh updates bindMatrixInverse = inverse(world).
            let inverse_model = model.inverse().ok_or_else(|| {
                loc.err(
                    ErrorKind::InvalidDirection,
                    "singular attached mesh transform",
                )
            })?;
            let mut weighted = Affine64([0.; 12]);
            for i in &b.influences[vertex.influences.clone()] {
                let slot = &b.palette[i.joint_slot as usize];
                let world = pose[slot.joint.index()];
                narrow(world.0, loc)?;
                let weighted_joint = world.compose(slot.geometry_to_joint);
                narrow(weighted_joint.0, loc)?;
                for (out, incoming) in weighted.0.iter_mut().zip(weighted_joint.0) {
                    *out += f64::from(i.weight) * incoming;
                }
            }
            // Reject singular blended linear map. A zero collapsed axis
            // has no well-defined tangent frame, even when N survives.
            if weighted.inverse().is_none() {
                return Err(loc.err(
                    ErrorKind::InvalidDirection,
                    "singular blended skin transform",
                ));
            }
            let skin_local = inverse_model.compose(weighted);
            normal = normal_transform(model, skin_local.transform_vector(normal), loc)?;
            tangent = tangent.map(|t| model.transform_vector(skin_local.transform_vector(t)));
            sign = 1.; // actual Three normal_vertex multiplies cross by tangent.w only.
        } else {
            normal = normal_transform(model, normal, loc)?;
            tangent = tangent.map(|t| model.transform_vector(t));
            sign = if convention == DirectionConvention::GeometricAffine {
                orientation(model, loc)?
            } else {
                1.
            };
        }
        let normal = normalized(normal, loc)?;
        let tangent = tangent.map(|t| normalized(t, loc)).transpose()?;
        let bitangent = match (tangent, handedness) {
            (Some(t), Some(w)) => Some(normalized(cross(normal, t).map(|v| v * w * sign), loc)?),
            _ => None,
        };
        Ok(DirectionFrame {
            normal,
            tangent,
            source_handedness: handedness,
            bitangent,
        })
    }
}
