//! Bounded contained source image decoding for the standalone material plan.
//! No GPU, filesystem, network, color-management transform, EXIF orientation,
//! new image parser or generated mipmaps. Exact source bytes remain in Scene.
use crate::material::{ImageViewKey, MaterialPlan, PlannedImage, PlannedView};
use m2m_scene::{ImageId, ImageMime};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Cursor;
use zune_jpeg::{
    zune_core::{
        bytestream::ZCursor, colorspace::ColorSpace as JpegColor, options::DecoderOptions,
    },
    JpegDecoder,
};

#[derive(Debug, Clone)]
pub struct DecodeLimits {
    pub image_edge: u32,
    pub encoded_bytes: usize,
    pub per_image_rgba_bytes: usize,
    pub aggregate_rgba_bytes: usize,
    pub aggregate_reserved_mip_bytes: usize,
    /// png crate's internal decoder allocation limit. Output and temporary
    /// conversion buffers are additionally checked independently.
    pub png_decoder_bytes: usize,
    /// Bound zune input size/dimensions and progressive scan work. This is
    /// not a guarantee of absolute process RAM consumption.
    pub jpeg_scans: usize,
}
impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            image_edge: 8192,
            encoded_bytes: 128 * 1024 * 1024,
            per_image_rgba_bytes: 32 * 1024 * 1024,
            aggregate_rgba_bytes: 128 * 1024 * 1024,
            aggregate_reserved_mip_bytes: 512 * 1024 * 1024,
            png_decoder_bytes: 64 * 1024 * 1024,
            jpeg_scans: 64,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceChannels {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Indexed,
    Ycbcr,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePixelFormat {
    pub mime: ImageMime,
    /// Encoded source channel model, not the normalized output model.
    pub channels: SourceChannels,
    pub components: u8,
    pub bits_per_component: u8,
    /// Authored alpha component or PNG tRNS.
    pub has_alpha: bool,
    pub palette_transparency: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageErrorKind {
    Limit,
    DimensionMismatch,
    UnsupportedFormat,
    Malformed,
    OutputMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageError {
    pub kind: ImageErrorKind,
    pub image: Option<ImageId>,
    pub detail: String,
}
impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} image {:?}: {}", self.kind, self.image, self.detail)
    }
}
impl std::error::Error for ImageError {}
type Result<T> = std::result::Result<T, ImageError>;
fn err(image: Option<ImageId>, kind: ImageErrorKind, detail: impl Into<String>) -> ImageError {
    ImageError {
        image,
        kind,
        detail: detail.into(),
    }
}
#[derive(Debug)]
pub struct DecodedImage {
    pub id: ImageId,
    pub source: SourcePixelFormat,
    pub dimensions: [u32; 2],
    /// Packed straight RGBA8 *encoded component values*, row-major in
    /// source raster order. No sRGB transfer applied here.
    pixels: Vec<u8>,
}
impl DecodedImage {
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }
    /// Transfer the owned decoder allocation without making a full texture copy.
    pub fn into_rgba(self) -> Vec<u8> {
        self.pixels
    }
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let [w, h] = self.dimensions;
        if x >= w || y >= h {
            return None;
        }
        let offset = ((y as usize) * (w as usize) + x as usize) * 4;
        self.pixels.get(offset..offset + 4)?.try_into().ok()
    }
}
#[derive(Debug)]
pub struct DecodedResources {
    images: BTreeMap<ImageId, DecodedImage>,
    views: BTreeMap<ImageViewKey, PlannedView>,
    pub allocated_rgba_bytes: usize,
    pub reserved_mip_bytes: usize,
}
impl DecodedResources {
    pub fn images(&self) -> &BTreeMap<ImageId, DecodedImage> {
        &self.images
    }
    pub fn views(&self) -> &BTreeMap<ImageViewKey, PlannedView> {
        &self.views
    }
    /// Same decoded image allocation for different transfer interpretations.
    /// No pre-linearized duplicate or alpha modifications.
    pub fn view_pixels(&self, key: ImageViewKey) -> Option<&DecodedImage> {
        self.views.get(&key)?;
        self.images.get(&key.image)
    }
}
impl MaterialPlan<'_, '_> {
    /// Preflight all projected source/output/mip budgets before decoding any
    /// image. Sequential decode; if any resource fails, entire result drops.
    pub fn decode_images(&self, limits: &DecodeLimits) -> Result<DecodedResources> {
        if self.encoded_bytes > limits.encoded_bytes
            || self.decoded_base_bytes > limits.aggregate_rgba_bytes
            || self.view_mip_bytes > limits.aggregate_reserved_mip_bytes
        {
            return Err(err(
                None,
                ImageErrorKind::Limit,
                "aggregate encoded, RGBA or reserved mip budget",
            ));
        }
        for (&id, im) in self.images() {
            check_dimensions(id, im.dimensions, im.dimensions, limits)?;
            if im.source.encoded.len() > limits.encoded_bytes {
                return Err(err(Some(id), ImageErrorKind::Limit, "encoded image bytes"));
            }
        }
        let mut images = BTreeMap::new();
        let mut allocated = 0usize;
        for (&id, im) in self.images() {
            let decoded = decode_one(im, limits)?;
            allocated = allocated
                .checked_add(decoded.rgba().len())
                .filter(|n| *n <= limits.aggregate_rgba_bytes)
                .ok_or_else(|| err(Some(id), ImageErrorKind::Limit, "decoded aggregate"))?;
            images.insert(id, decoded);
        }
        if allocated != self.decoded_base_bytes {
            return Err(err(
                None,
                ImageErrorKind::OutputMismatch,
                "planned and decoded bytes differ",
            ));
        }
        Ok(DecodedResources {
            images,
            views: self.views().clone(),
            allocated_rgba_bytes: allocated,
            reserved_mip_bytes: self.view_mip_bytes,
        })
    }
}
fn check_dimensions(
    id: ImageId,
    expected: [u32; 2],
    actual: [u32; 2],
    limits: &DecodeLimits,
) -> Result<usize> {
    if actual != expected {
        return Err(err(
            Some(id),
            ImageErrorKind::DimensionMismatch,
            "decoder and source header dimensions disagree",
        ));
    }
    if actual.into_iter().any(|v| v == 0 || v > limits.image_edge) {
        return Err(err(Some(id), ImageErrorKind::Limit, "image edge"));
    }
    (actual[0] as usize)
        .checked_mul(actual[1] as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|n| *n <= limits.per_image_rgba_bytes)
        .ok_or_else(|| err(Some(id), ImageErrorKind::Limit, "RGBA output bytes"))
}
fn png_error(id: ImageId, e: png::DecodingError) -> ImageError {
    let kind = if matches!(e, png::DecodingError::LimitsExceeded) {
        ImageErrorKind::Limit
    } else {
        ImageErrorKind::Malformed
    };
    err(Some(id), kind, e.to_string())
}
fn jpeg_error(id: ImageId, e: zune_jpeg::errors::DecodeErrors) -> ImageError {
    use zune_jpeg::errors::DecodeErrors::*;
    let kind = match &e {
        Unsupported(_) => ImageErrorKind::UnsupportedFormat,
        LargeDimensions(_) => ImageErrorKind::Limit,
        SofError(message) if message.contains("bits of precision") => {
            ImageErrorKind::UnsupportedFormat
        }
        _ => ImageErrorKind::Malformed,
    };
    err(Some(id), kind, e.to_string())
}
/// Decode one codec-authorized, contained source image without requiring a
/// synthetic material or geometry. Both GLB and FBX can reuse the same
/// checked decoding authority. The caller must enforce aggregate limits
/// across multiple calls; this function enforces both per-image and
/// aggregate limits for the single returned allocation. No mip reservation
/// or color management is implied by decoding one base image.
pub fn decode_contained_image(
    id: ImageId,
    source: &m2m_scene::Image,
    limits: &DecodeLimits,
) -> Result<DecodedImage> {
    let dimensions = source.dimensions.ok_or_else(|| {
        err(
            Some(id),
            ImageErrorKind::DimensionMismatch,
            "missing source dimensions",
        )
    })?;
    if source.encoded.len() > limits.encoded_bytes {
        return Err(err(Some(id), ImageErrorKind::Limit, "encoded image bytes"));
    }
    let decoded_base_bytes = check_dimensions(id, dimensions, dimensions, limits)?;
    if decoded_base_bytes > limits.aggregate_rgba_bytes {
        return Err(err(Some(id), ImageErrorKind::Limit, "decoded aggregate"));
    }
    decode_one(
        &PlannedImage {
            id,
            source,
            dimensions,
            decoded_base_bytes,
        },
        limits,
    )
}

fn decode_one(im: &PlannedImage<'_>, limits: &DecodeLimits) -> Result<DecodedImage> {
    let id = im.id;
    let (source, pixels) = match im.source.mime {
        ImageMime::Png => decode_png(im, limits)?,
        ImageMime::Jpeg => decode_jpeg(im, limits)?,
    };
    if pixels.len() != im.decoded_base_bytes {
        return Err(err(
            Some(id),
            ImageErrorKind::OutputMismatch,
            "decoded RGBA length",
        ));
    }
    Ok(DecodedImage {
        id,
        source,
        dimensions: im.dimensions,
        pixels,
    })
}
fn decode_png(
    im: &PlannedImage<'_>,
    limits: &DecodeLimits,
) -> Result<(SourcePixelFormat, Vec<u8>)> {
    let id = im.id;
    let bytes = &im.source.encoded;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || !bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82") {
        return Err(err(
            Some(id),
            ImageErrorKind::Malformed,
            "PNG signature/IEND envelope",
        ));
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: limits.png_decoder_bytes,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND);
    let header = decoder.read_header_info().map_err(|e| png_error(id, e))?;
    let len = check_dimensions(id, im.dimensions, [header.width, header.height], limits)?;
    let color = header.color_type;
    let bits = header.bit_depth as u8;
    // Do not truncate 16-bit source samples into an RGBA8 contract.
    if header.bit_depth == png::BitDepth::Sixteen {
        return Err(err(
            Some(id),
            ImageErrorKind::UnsupportedFormat,
            "16-bit PNG requires qualified higher precision output",
        ));
    }
    let mut reader = decoder.read_info().map_err(|e| png_error(id, e))?;
    if reader.info().animation_control.is_some() || reader.info().frame_control.is_some() {
        return Err(err(
            Some(id),
            ImageErrorKind::UnsupportedFormat,
            "animated PNG not supported",
        ));
    }
    let transparency = reader.info().trns.is_some();
    let source = SourcePixelFormat {
        mime: ImageMime::Png,
        channels: match color {
            png::ColorType::Grayscale => SourceChannels::Gray,
            png::ColorType::GrayscaleAlpha => SourceChannels::GrayAlpha,
            png::ColorType::Rgb => SourceChannels::Rgb,
            png::ColorType::Rgba => SourceChannels::Rgba,
            png::ColorType::Indexed => SourceChannels::Indexed,
        },
        components: color.samples() as u8,
        bits_per_component: bits,
        has_alpha: matches!(color, png::ColorType::Rgba | png::ColorType::GrayscaleAlpha)
            || transparency,
        palette_transparency: color == png::ColorType::Indexed && transparency,
    };
    let expected = reader.output_buffer_size();
    if expected > len || expected == 0 {
        return Err(err(
            Some(id),
            ImageErrorKind::OutputMismatch,
            "PNG temporary output byte count",
        ));
    }
    let mut raw = vec![0; expected];
    let frame = reader.next_frame(&mut raw).map_err(|e| png_error(id, e))?;
    let pixels = (im.dimensions[0] as usize) * (im.dimensions[1] as usize);
    let components = frame.color_type.samples();
    if [frame.width, frame.height] != im.dimensions
        || frame.bit_depth != png::BitDepth::Eight
        || frame.buffer_size() != pixels * components
        || raw.len() != frame.buffer_size()
    {
        return Err(err(
            Some(id),
            ImageErrorKind::OutputMismatch,
            "PNG decoded frame shape",
        ));
    }
    reader.finish().map_err(|e| png_error(id, e))?;
    if reader.info().animation_control.is_some() || reader.info().frame_control.is_some() {
        return Err(err(
            Some(id),
            ImageErrorKind::UnsupportedFormat,
            "animated PNG not supported",
        ));
    }
    // Straight alpha and sample codes retained. Palette / low-depth expansion
    // occurs in png crate. No premultiplication or color-space conversion.
    let rgba = match frame.color_type {
        png::ColorType::Rgba => raw,
        png::ColorType::Rgb => expand::<3>(raw, len, |p| [p[0], p[1], p[2], 255]),
        png::ColorType::Grayscale => expand::<1>(raw, len, |p| [p[0], p[0], p[0], 255]),
        png::ColorType::GrayscaleAlpha => expand::<2>(raw, len, |p| [p[0], p[0], p[0], p[1]]),
        png::ColorType::Indexed => {
            return Err(err(
                Some(id),
                ImageErrorKind::OutputMismatch,
                "PNG palette not expanded",
            ))
        }
    };
    Ok((source, rgba))
}
fn expand<const N: usize>(
    raw: Vec<u8>,
    len: usize,
    convert: impl Fn([u8; N]) -> [u8; 4],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    for &p in raw.as_chunks::<N>().0 {
        out.extend(convert(p));
    }
    out
}
fn decode_jpeg(
    im: &PlannedImage<'_>,
    limits: &DecodeLimits,
) -> Result<(SourcePixelFormat, Vec<u8>)> {
    let id = im.id;
    let bytes = &im.source.encoded;
    if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(err(
            Some(id),
            ImageErrorKind::Malformed,
            "JPEG signature/EOI envelope",
        ));
    }
    let opts = DecoderOptions::new_safe()
        .set_strict_mode(true)
        .set_use_unsafe(false)
        .set_max_width(limits.image_edge as usize)
        .set_max_height(limits.image_edge as usize)
        .jpeg_set_max_scans(limits.jpeg_scans)
        .jpeg_set_out_colorspace(JpegColor::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes.as_slice()), opts);
    decoder.decode_headers().map_err(|e| jpeg_error(id, e))?;
    let info = decoder
        .info()
        .ok_or_else(|| err(Some(id), ImageErrorKind::Malformed, "JPEG header absent"))?;
    let len = check_dimensions(
        id,
        im.dimensions,
        [u32::from(info.width), u32::from(info.height)],
        limits,
    )?;
    if info.multi_picture_information.is_some() || !info.gain_map_info.is_empty() {
        return Err(err(
            Some(id),
            ImageErrorKind::UnsupportedFormat,
            "JPEG multi-picture/HDR gain maps",
        ));
    }
    let channels = match (decoder.input_colorspace(), info.components) {
        (Some(JpegColor::Luma), 1) => SourceChannels::Gray,
        (Some(JpegColor::RGB), 3) => SourceChannels::Rgb,
        (Some(JpegColor::YCbCr), 3) => SourceChannels::Ycbcr,
        _ => {
            return Err(err(
                Some(id),
                ImageErrorKind::UnsupportedFormat,
                "JPEG component/color model not qualified",
            ))
        }
    };
    if info.pixel_density != 8 {
        return Err(err(
            Some(id),
            ImageErrorKind::UnsupportedFormat,
            "non-8-bit JPEG",
        ));
    }
    if decoder.output_buffer_size() != Some(len) {
        return Err(err(
            Some(id),
            ImageErrorKind::OutputMismatch,
            "JPEG RGBA decoder output size",
        ));
    }
    let mut rgba = vec![0; len];
    decoder
        .decode_into(&mut rgba)
        .map_err(|e| jpeg_error(id, e))?;
    if rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
        return Err(err(
            Some(id),
            ImageErrorKind::OutputMismatch,
            "JPEG output must have implicit opaque alpha",
        ));
    }
    Ok((
        SourcePixelFormat {
            mime: ImageMime::Jpeg,
            channels,
            components: info.components,
            bits_per_component: 8,
            has_alpha: false,
            palette_transparency: false,
        },
        rgba,
    ))
}

#[cfg(test)]
mod single_contained_image_tests {
    use super::*;
    fn source(bytes: &[u8], dimensions: Option<[u32; 2]>) -> m2m_scene::Image {
        m2m_scene::Image {
            name: "synthetic contained".into(),
            mime: ImageMime::Png,
            encoded: bytes.to_vec(),
            sha256: None,
            dimensions,
        }
    }
    #[test]
    fn exact_fbx_and_glb_shared_decoder_rgba_and_alpha() {
        let id = ImageId::new(0);
        let fbx = source(
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/external-authored.png"),
            Some([2, 2]),
        );
        let result = decode_contained_image(id, &fbx, &DecodeLimits::default()).unwrap();
        // Independent Pillow exact RGBA8 top-to-bottom source row order.
        assert_eq!(
            result.rgba(),
            &[0, 0, 255, 255, 255, 255, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255]
        );
        assert_eq!(result.dimensions, [2, 2]);
        let rgba = source(include_bytes!("../tests/fixtures/rgba.png"), Some([2, 2]));
        let result = decode_contained_image(id, &rgba, &DecodeLimits::default()).unwrap();
        assert_eq!(
            result.rgba(),
            &[0, 1, 2, 0, 64, 10, 20, 1, 128, 70, 80, 127, 255, 80, 40, 255]
        );
        assert!(result.source.has_alpha);
    }
    #[test]
    fn single_resource_limits_and_envelope_refusal_match_shared_decoder() {
        let id = ImageId::new(1);
        let bytes = include_bytes!("../tests/fixtures/rgba.png");
        let s = source(bytes, Some([2, 2]));
        for limits in [
            DecodeLimits {
                encoded_bytes: bytes.len() - 1,
                ..Default::default()
            },
            DecodeLimits {
                image_edge: 1,
                ..Default::default()
            },
            DecodeLimits {
                per_image_rgba_bytes: 15,
                ..Default::default()
            },
            DecodeLimits {
                aggregate_rgba_bytes: 15,
                ..Default::default()
            },
        ] {
            assert_eq!(
                decode_contained_image(id, &s, &limits).unwrap_err().kind,
                ImageErrorKind::Limit
            );
        }
        let limits = DecodeLimits::default();
        for dims in [None, Some([1, 4])] {
            assert_eq!(
                decode_contained_image(id, &source(bytes, dims), &limits)
                    .unwrap_err()
                    .kind,
                ImageErrorKind::DimensionMismatch
            );
        }
        assert_eq!(
            decode_contained_image(
                id,
                &source(&bytes[..bytes.len() - 1], Some([2, 2])),
                &limits
            )
            .unwrap_err()
            .kind,
            ImageErrorKind::Malformed
        );
        let sixteen = source(include_bytes!("../tests/fixtures/16bit.png"), Some([2, 2]));
        assert!(decode_contained_image(id, &sixteen, &limits).is_err());
    }
}
