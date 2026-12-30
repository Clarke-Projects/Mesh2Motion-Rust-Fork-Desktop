//! Standalone generated RGBA8 mip representation. Not a source mip chain,
//! sampler implementation, shader, or alteration of the existing renderer.
use crate::{
    image::DecodedResources,
    material::{decode_texel, ImageViewKey, Transfer},
};
use std::collections::BTreeMap;
use std::fmt;

/// Shared canonical floor-halving layout for both plan byte reservation and
/// actual generation, including source level zero.
pub(crate) fn level_dimensions(base: [u32; 2]) -> impl Iterator<Item = [u32; 2]> {
    std::iter::successors(Some(base), |&[w, h]| {
        (w > 1 || h > 1).then_some([(w / 2).max(1), (h / 2).max(1)])
    })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MipKernel {
    /// Exact proportional texel-overlap box for odd and even extents.
    /// RGB uses the view's declared transfer, alpha always linear. Normal
    /// maps receive raw linear channel averages, not renormalization.
    AreaBoxRgba8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GeneratedViewKey {
    pub source: ImageViewKey,
    pub kernel: MipKernel,
}
#[derive(Debug, Clone)]
pub struct MipLimits {
    pub views: usize,
    pub levels_per_view: usize,
    pub generated_bytes: usize,
    /// Full conceptual GPU chains including base per view, not actual CPU
    /// allocation, because source base pixels are shared.
    pub full_view_bytes: usize,
}
impl Default for MipLimits {
    fn default() -> Self {
        Self {
            views: 16_384,
            levels_per_view: 32,
            generated_bytes: 256 * 1024 * 1024,
            full_view_bytes: 512 * 1024 * 1024,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MipErrorKind {
    Limit,
    SourceMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MipError {
    pub kind: MipErrorKind,
    pub source: Option<ImageViewKey>,
    pub detail: &'static str,
}
impl fmt::Display for MipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} view {:?}: {}", self.kind, self.source, self.detail)
    }
}
impl std::error::Error for MipError {}
type Result<T> = std::result::Result<T, MipError>;
fn err(source: Option<ImageViewKey>, kind: MipErrorKind, detail: &'static str) -> MipError {
    MipError {
        kind,
        source,
        detail,
    }
}
fn bytes([w, h]: [u32; 2], key: ImageViewKey) -> Result<usize> {
    (w as usize)
        .checked_mul(h as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| err(Some(key), MipErrorKind::Limit, "level byte overflow"))
}
fn add(total: &mut usize, value: usize, max: usize, key: ImageViewKey) -> Result<()> {
    *total = total
        .checked_add(value)
        .filter(|n| *n <= max)
        .ok_or_else(|| err(Some(key), MipErrorKind::Limit, "mip byte budget"))?;
    Ok(())
}
#[derive(Debug)]
pub struct GeneratedLevel {
    pub dimensions: [u32; 2],
    pixels: Vec<u8>,
}
impl GeneratedLevel {
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }
}
#[derive(Debug)]
pub struct GeneratedView {
    pub source_dimensions: [u32; 2],
    /// No source-claimed authored mip levels. These begin at level one.
    pub levels: Vec<GeneratedLevel>,
}
#[derive(Debug, Clone, Copy)]
pub struct LevelRef<'a> {
    pub dimensions: [u32; 2],
    pub rgba: &'a [u8],
    pub generated: bool,
}
#[derive(Debug)]
pub struct GeneratedMips<'a> {
    source: &'a DecodedResources,
    views: BTreeMap<GeneratedViewKey, GeneratedView>,
    pub generated_bytes: usize,
    pub full_view_bytes: usize,
}
impl GeneratedMips<'_> {
    pub fn views(&self) -> &BTreeMap<GeneratedViewKey, GeneratedView> {
        &self.views
    }
    pub fn level(&self, key: GeneratedViewKey, level: usize) -> Option<LevelRef<'_>> {
        let view = self.views.get(&key)?;
        if level == 0 {
            let image = self.source.view_pixels(key.source)?;
            Some(LevelRef {
                dimensions: image.dimensions,
                rgba: image.rgba(),
                generated: false,
            })
        } else {
            let level = view.levels.get(level - 1)?;
            Some(LevelRef {
                dimensions: level.dimensions,
                rgba: level.rgba(),
                generated: true,
            })
        }
    }
}
impl DecodedResources {
    /// Full chain forecast before any allocation; share source level zero
    /// across views and allocate only generated lower levels. The generated
    /// representation has its own kernel-qualified identity.
    pub fn generate_mips(
        &self,
        kernel: MipKernel,
        limits: &MipLimits,
    ) -> Result<GeneratedMips<'_>> {
        if self.views().len() > limits.views {
            return Err(err(None, MipErrorKind::Limit, "view count"));
        }
        let mut generated = 0usize;
        let mut full = 0usize;
        for (&key, view) in self.views() {
            let image = self.view_pixels(key).ok_or_else(|| {
                err(
                    Some(key),
                    MipErrorKind::SourceMismatch,
                    "source view missing",
                )
            })?;
            let base = image.dimensions;
            if base.contains(&0) || bytes(base, key)? != image.rgba().len() {
                return Err(err(
                    Some(key),
                    MipErrorKind::SourceMismatch,
                    "source raster shape",
                ));
            }
            let mut view_bytes = 0usize;
            for (i, dims) in level_dimensions(base).enumerate() {
                if i >= limits.levels_per_view {
                    return Err(err(Some(key), MipErrorKind::Limit, "levels per view"));
                }
                let n = bytes(dims, key)?;
                add(&mut view_bytes, n, usize::MAX, key)?;
                add(&mut full, n, limits.full_view_bytes, key)?;
                if i != 0 {
                    add(&mut generated, n, limits.generated_bytes, key)?;
                }
            }
            if view_bytes != view.full_mip_bytes {
                return Err(err(
                    Some(key),
                    MipErrorKind::SourceMismatch,
                    "reserved mip shape",
                ));
            }
        }
        if full != self.reserved_mip_bytes {
            return Err(err(
                None,
                MipErrorKind::SourceMismatch,
                "reserved full mip bytes",
            ));
        }
        let srgb_lut = std::array::from_fn::<_, 256, _>(|i| {
            decode_texel([i as u8; 4], Transfer::SrgbRgbLinearAlpha)[0]
        });
        let mut views = BTreeMap::new();
        for &source in self.views().keys() {
            let image = self.view_pixels(source).expect("preflight source");
            let mut levels: Vec<GeneratedLevel> = Vec::new();
            for dims in level_dimensions(image.dimensions).skip(1) {
                let (prev, rgba) = levels
                    .last()
                    .map(|l| (l.dimensions, l.rgba()))
                    .unwrap_or((image.dimensions, image.rgba()));
                let pixels = area_reduce(prev, rgba, dims, source.transfer, &srgb_lut);
                levels.push(GeneratedLevel {
                    dimensions: dims,
                    pixels,
                });
            }
            views.insert(
                GeneratedViewKey { source, kernel },
                GeneratedView {
                    source_dimensions: image.dimensions,
                    levels,
                },
            );
        }
        Ok(GeneratedMips {
            source: self,
            views,
            generated_bytes: generated,
            full_view_bytes: full,
        })
    }
}
fn encode_srgb(v: f64) -> u8 {
    let v = v.clamp(0., 1.);
    let s = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    };
    (s * 255.).round().clamp(0., 255.) as u8
}
fn overlap(a: u64, b: u64, c: u64, d: u64) -> u64 {
    b.min(d).saturating_sub(a.max(c))
}
/// Called only after shape and allocation preflight. Use integer overlap
/// numerators in scaled source coordinates; each destination texel's total
/// area is exactly sw*sh. All linear channel sums use u128 exact arithmetic.
fn area_reduce(
    [sw, sh]: [u32; 2],
    src: &[u8],
    [dw, dh]: [u32; 2],
    transfer: Transfer,
    lut: &[f64; 256],
) -> Vec<u8> {
    let [sw, sh, dw, dh] = [sw, sh, dw, dh].map(u64::from);
    let denom = sw * sh;
    let mut out = Vec::with_capacity((dw * dh * 4) as usize);
    for y in 0..dh {
        let top = y * sh;
        let bottom = (y + 1) * sh;
        for x in 0..dw {
            let left = x * sw;
            let right = (x + 1) * sw;
            let mut ints = [0u128; 4];
            let mut linear_rgb = [0.; 3];
            for sy in top / dh..bottom.div_ceil(dh) {
                let oy = overlap(top, bottom, sy * dh, (sy + 1) * dh);
                for sx in left / dw..right.div_ceil(dw) {
                    let ox = overlap(left, right, sx * dw, (sx + 1) * dw);
                    let weight = ox * oy;
                    let at = ((sy * sw + sx) * 4) as usize;
                    for c in 0..4 {
                        let code = src[at + c];
                        if c < 3 && transfer == Transfer::SrgbRgbLinearAlpha {
                            linear_rgb[c] += lut[code as usize] * weight as f64;
                        } else {
                            ints[c] += u128::from(code) * u128::from(weight);
                        }
                    }
                }
            }
            for c in 0..4 {
                let code = if c < 3 && transfer == Transfer::SrgbRgbLinearAlpha {
                    encode_srgb(linear_rgb[c] / denom as f64)
                } else {
                    ((ints[c] + u128::from(denom / 2)) / u128::from(denom)) as u8
                };
                out.push(code);
            }
        }
    }
    out
}
