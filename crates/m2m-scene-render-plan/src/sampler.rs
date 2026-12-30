//! Exact source sampler capability projection; no WGPU or pixel sampling.
//! Missing source filter choices remain missing, not guessed renderer defaults.
use crate::material::{MaterialPlan, TextureSlot};
use m2m_scene::{MagFilter, MaterialId, MinFilter, SamplerId, TextureId, TextureRole, Wrap};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Linear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MipSelection {
    LevelZeroOnly,
    Nearest,
    Linear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerIntent {
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub magnification: Filter,
    pub minification: Filter,
    pub mip_selection: MipSelection,
}
/// Any missing field remains an independently unqualified source choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceSampler {
    Absent,
    Explicit {
        id: SamplerId,
        wrap_u: Wrap,
        wrap_v: Wrap,
        mag: Option<MagFilter>,
        min: Option<MinFilter>,
    },
}
#[derive(Debug, Clone, Default)]
pub struct SamplerCapabilities {
    /// Optional per-axis allowed wrap modes and filter variants.
    pub wraps: Option<Vec<Wrap>>,
    pub mag: Option<Vec<MagFilter>>,
    pub min: Option<Vec<MinFilter>>,
    pub require_exact_intent: bool,
    pub max_textures: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplerErrorKind {
    AbsentSampler,
    AbsentMagnification,
    AbsentMinification,
    Wrap(Wrap),
    Magnification(MagFilter),
    Minification(MinFilter),
    Limit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerError {
    pub kind: SamplerErrorKind,
    pub material: MaterialId,
    pub role: TextureRole,
    pub texture: TextureId,
}
impl fmt::Display for SamplerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} material {:?} role {:?} texture {:?}",
            self.kind, self.material, self.role, self.texture
        )
    }
}
impl std::error::Error for SamplerError {}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedSampler {
    pub source: SourceSampler,
    /// A complete explicit source choice only. LevelZeroOnly requires
    /// LOD clamp to 0; never substitute nearest mip between levels.
    pub intent: Option<SamplerIntent>,
}
fn convert(
    material: MaterialId,
    slot: &TextureSlot<'_>,
    caps: &SamplerCapabilities,
) -> Result<PlannedSampler, SamplerError> {
    let err = |kind| SamplerError {
        kind,
        material,
        role: slot.binding.role,
        texture: slot.binding.texture,
    };
    let (Some(id), Some(s)) = (slot.texture.sampler, slot.sampler) else {
        if caps.require_exact_intent {
            return Err(err(SamplerErrorKind::AbsentSampler));
        }
        return Ok(PlannedSampler {
            source: SourceSampler::Absent,
            intent: None,
        });
    };
    for wrap in [s.wrap_u, s.wrap_v] {
        if caps
            .wraps
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&wrap))
        {
            return Err(err(SamplerErrorKind::Wrap(wrap)));
        }
    }
    if let Some(mag) = s.mag {
        if caps
            .mag
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&mag))
        {
            return Err(err(SamplerErrorKind::Magnification(mag)));
        }
    } else if caps.require_exact_intent {
        return Err(err(SamplerErrorKind::AbsentMagnification));
    }
    if let Some(min) = s.min {
        if caps
            .min
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&min))
        {
            return Err(err(SamplerErrorKind::Minification(min)));
        }
    } else if caps.require_exact_intent {
        return Err(err(SamplerErrorKind::AbsentMinification));
    }
    let intent = s.mag.zip(s.min).map(|(mag, min)| {
        let magnification = match mag {
            MagFilter::Nearest => Filter::Nearest,
            MagFilter::Linear => Filter::Linear,
        };
        let (minification, mip_selection) = match min {
            MinFilter::Nearest => (Filter::Nearest, MipSelection::LevelZeroOnly),
            MinFilter::Linear => (Filter::Linear, MipSelection::LevelZeroOnly),
            MinFilter::NearestMipmapNearest => (Filter::Nearest, MipSelection::Nearest),
            MinFilter::LinearMipmapNearest => (Filter::Linear, MipSelection::Nearest),
            MinFilter::NearestMipmapLinear => (Filter::Nearest, MipSelection::Linear),
            MinFilter::LinearMipmapLinear => (Filter::Linear, MipSelection::Linear),
        };
        SamplerIntent {
            wrap_u: s.wrap_u,
            wrap_v: s.wrap_v,
            magnification,
            minification,
            mip_selection,
        }
    });
    Ok(PlannedSampler {
        source: SourceSampler::Explicit {
            id,
            wrap_u: s.wrap_u,
            wrap_v: s.wrap_v,
            mag: s.mag,
            min: s.min,
        },
        intent,
    })
}
impl MaterialPlan<'_, '_> {
    /// Preserve texture identity even when several textures share an image or
    /// sampler. No absent sampler gets an invented state. Capability checks
    /// occur before returned plan and report exact originating material/role.
    pub fn sampler_plan(
        &self,
        caps: &SamplerCapabilities,
    ) -> Result<BTreeMap<TextureId, PlannedSampler>, SamplerError> {
        let mut out = BTreeMap::new();
        for (&mid, m) in self.materials() {
            for slot in &m.slots {
                if out.contains_key(&slot.binding.texture) {
                    continue;
                }
                if caps.max_textures.is_some_and(|max| out.len() >= max) {
                    return Err(SamplerError {
                        kind: SamplerErrorKind::Limit,
                        material: mid,
                        role: slot.binding.role,
                        texture: slot.binding.texture,
                    });
                }
                out.insert(slot.binding.texture, convert(mid, slot, caps)?);
            }
        }
        Ok(out)
    }
}
