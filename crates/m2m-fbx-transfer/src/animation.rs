//! Canonical animation -> bounded editor transfer. Preserve authored channel
//! order, stable node identity, keys, interpolation and tangents; do not infer
//! an undocumented bake cadence or normalize source quaternions.
use m2m_scene::{ChannelValue, ClipProvenance, Interpolation, Track, ValidatedScene};
use serde::Serialize;

const MAX_CHANNELS: usize = 32_768;
const MAX_KEYS: usize = 250_000;
const MAX_SCALARS: usize = 4_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationTransferError {
    ResourceLimit,
    /// Three's key arrays use Float32. Distinct times may not collide there.
    Float32TimeCollision,
    Float32ValueOverflow,
}
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provenance {
    Authored,
    Baked {
        source_take: String,
        sample_rate: Option<[u32; 2]>,
    },
}
#[derive(Debug, Serialize)]
pub struct ClipTransfer {
    pub name: String,
    pub duration: f64,
    pub provenance: Provenance,
    pub channels: Vec<ChannelTransfer>,
}
#[derive(Debug, Serialize)]
pub struct ChannelTransfer {
    pub node: usize,
    pub property: &'static str,
    pub interpolation: &'static str,
    pub width: usize,
    pub keys: Vec<KeyTransfer>,
}
#[derive(Debug, Serialize)]
pub struct KeyTransfer {
    pub time: f64,
    pub value: Vec<f64>,
    pub in_tangent: Option<Vec<f64>>,
    pub out_tangent: Option<Vec<f64>>,
}
#[derive(Default)]
struct Budget {
    channels: usize,
    keys: usize,
    scalars: usize,
}
fn add(target: &mut usize, amount: usize, max: usize) -> Result<(), AnimationTransferError> {
    *target = target
        .checked_add(amount)
        .filter(|n| *n <= max)
        .ok_or(AnimationTransferError::ResourceLimit)?;
    Ok(())
}
fn interpolation(i: Interpolation) -> &'static str {
    match i {
        Interpolation::Step => "step",
        Interpolation::Linear => "linear",
        Interpolation::CubicSpline => "cubic_spline",
    }
}
fn key(
    time: f64,
    value: &[f64],
    incoming: Option<&[f64]>,
    outgoing: Option<&[f64]>,
    previous: &mut Option<f32>,
    budget: &mut Budget,
) -> Result<KeyTransfer, AnimationTransferError> {
    // Preserve original source f64 values in transport. Check Float32 render
    // representability separately; never silently collapse timestamps.
    let f = time as f32;
    if !f.is_finite() || previous.is_some_and(|p| f <= p) {
        return Err(AnimationTransferError::Float32TimeCollision);
    }
    *previous = Some(f);
    add(&mut budget.keys, 1, MAX_KEYS)?;
    for v in std::iter::once(value).chain(incoming).chain(outgoing) {
        add(&mut budget.scalars, v.len(), MAX_SCALARS)?;
        if v.iter().any(|&v| !(v as f32).is_finite()) {
            return Err(AnimationTransferError::Float32ValueOverflow);
        }
    }
    Ok(KeyTransfer {
        time,
        value: value.to_vec(),
        in_tangent: incoming.map(<[f64]>::to_vec),
        out_tangent: outgoing.map(<[f64]>::to_vec),
    })
}
fn track<const N: usize>(
    node: usize,
    property: &'static str,
    t: &Track<N>,
    budget: &mut Budget,
) -> Result<ChannelTransfer, AnimationTransferError> {
    let mut previous = None;
    let keys = t
        .keys
        .iter()
        .map(|k| {
            key(
                k.time,
                &k.value,
                k.in_tangent.as_ref().map(|t| t.as_slice()),
                k.out_tangent.as_ref().map(|t| t.as_slice()),
                &mut previous,
                budget,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ChannelTransfer {
        node,
        property,
        interpolation: interpolation(t.interpolation),
        width: N,
        keys,
    })
}
pub fn project_animations(
    scene: &ValidatedScene,
) -> Result<Vec<ClipTransfer>, AnimationTransferError> {
    let mut budget = Budget::default();
    if scene.scene().clips.len() > MAX_CHANNELS {
        return Err(AnimationTransferError::ResourceLimit);
    }
    let mut clips = Vec::with_capacity(scene.scene().clips.len());
    for clip in &scene.scene().clips {
        add(&mut budget.channels, clip.channels.len(), MAX_CHANNELS)?;
        if !(clip.duration as f32).is_finite() {
            return Err(AnimationTransferError::Float32TimeCollision);
        }
        let mut channels = Vec::with_capacity(clip.channels.len());
        for ch in &clip.channels {
            let node = ch.node.index();
            let wire = match &ch.values {
                ChannelValue::Translation(t) => track(node, "translation", t, &mut budget)?,
                ChannelValue::Rotation(t) => track(node, "rotation", t, &mut budget)?,
                ChannelValue::Scale(t) => track(node, "scale", t, &mut budget)?,
                ChannelValue::MorphWeights(t) => {
                    let mut previous = None;
                    let keys = t
                        .keys
                        .iter()
                        .map(|k| {
                            key(
                                k.time,
                                &k.weights,
                                k.in_tangent.as_deref(),
                                k.out_tangent.as_deref(),
                                &mut previous,
                                &mut budget,
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    ChannelTransfer {
                        node,
                        property: "morph_weights",
                        interpolation: interpolation(t.interpolation),
                        width: keys.first().map_or(0, |k| k.value.len()),
                        keys,
                    }
                }
            };
            channels.push(wire);
        }
        let provenance = match &clip.provenance {
            ClipProvenance::Authored => Provenance::Authored,
            ClipProvenance::Baked {
                source_take,
                sample_rate,
            } => Provenance::Baked {
                source_take: source_take.clone(),
                sample_rate: sample_rate.map(|r| [r.numerator, r.denominator]),
            },
        };
        clips.push(ClipTransfer {
            name: clip.name.clone(),
            duration: clip.duration,
            provenance,
            channels,
        });
    }
    Ok(clips)
}
#[cfg(test)]
mod tests {
    use super::*;
    use m2m_scene::*;
    fn scene(track: Track<3>) -> ValidatedScene {
        Scene {
            nodes: vec![Node {
                name: "animated".into(),
                source_id: Some("42".into()),
                parent: None,
                local: Affine64::IDENTITY,
                instance: None,
            }],
            roots: vec![RootSet {
                name: "root".into(),
                roots: vec![NodeId::new(0)],
            }],
            default_root_set: Some(RootSetId::new(0)),
            clips: vec![AnimationClip {
                name: "source".into(),
                duration: 2.,
                provenance: ClipProvenance::Baked {
                    source_take: "take".into(),
                    sample_rate: Some(FrameRate {
                        numerator: 30000,
                        denominator: 1001,
                    }),
                },
                channels: vec![Channel {
                    node: NodeId::new(0),
                    values: ChannelValue::Translation(track),
                }],
            }],
            ..Scene::default()
        }
        .validate(&Limits::default())
        .unwrap()
    }
    fn k(time: f64, value: [f64; 3]) -> Key<3> {
        Key {
            time,
            value,
            in_tangent: None,
            out_tangent: None,
        }
    }
    #[test]
    fn exact_interpolation_provenance_constant_keys_end_hold() {
        let v = scene(Track {
            interpolation: Interpolation::Linear,
            keys: vec![k(0., [0., -0., 0.]), k(1., [0., -0., 0.])],
        });
        let out = project_animations(&v).unwrap();
        assert_eq!(out[0].duration, 2.);
        let c = &out[0].channels[0];
        assert_eq!(c.interpolation, "linear");
        assert_eq!(c.keys.len(), 2);
        assert_eq!(c.keys[0].value[1].to_bits(), (-0.0f64).to_bits());
        assert_eq!(c.keys[1].time, 1.);
        assert!(matches!(
            out[0].provenance,
            Provenance::Baked {
                sample_rate: Some([30000, 1001]),
                ..
            }
        ));
    }
    #[test]
    fn cubic_tangents_are_not_silently_discarded() {
        let v = scene(Track {
            interpolation: Interpolation::CubicSpline,
            keys: vec![Key {
                time: 0.,
                value: [1., 2., 3.],
                in_tangent: Some([4., 5., 6.]),
                out_tangent: Some([7., 8., 9.]),
            }],
        });
        let out = project_animations(&v).unwrap();
        let k = &out[0].channels[0].keys[0];
        assert_eq!(out[0].channels[0].interpolation, "cubic_spline");
        assert_eq!(k.in_tangent, Some(vec![4., 5., 6.]));
        assert_eq!(k.out_tangent, Some(vec![7., 8., 9.]));
    }
    #[test]
    fn collision_and_overflow_refused() {
        let v = scene(Track {
            interpolation: Interpolation::Step,
            keys: vec![
                k(1., [0.; 3]),
                k(f64::from_bits(1.0f64.to_bits() + 1), [1.; 3]),
            ],
        });
        assert_eq!(
            project_animations(&v).unwrap_err(),
            AnimationTransferError::Float32TimeCollision
        );
        let v = scene(Track {
            interpolation: Interpolation::Linear,
            keys: vec![k(0., [f64::MAX, 0., 0.])],
        });
        assert_eq!(
            project_animations(&v).unwrap_err(),
            AnimationTransferError::Float32ValueOverflow
        );
    }
}
