//! Decode the actual shipped WebP posters using system libwebp. This is a
//! bounded FFI surface, not a pre-generated developer PNG mirror.
use gtk::{gdk, glib};
use std::path::Path;
const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_PIXELS: usize = 1024 * 1024;
#[link(name = "webp")]
extern "C" {
    fn WebPGetInfo(data: *const u8, data_size: usize, width: *mut i32, height: *mut i32) -> i32;
    fn WebPDecodeRGBAInto(
        data: *const u8,
        data_size: usize,
        output: *mut u8,
        output_size: usize,
        stride: i32,
    ) -> *mut u8;
}
pub fn decode(bytes: &[u8]) -> Result<(i32, i32, Vec<u8>), String> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err("Invalid WebP byte extent".into());
    }
    let (mut width, mut height) = (0, 0);
    // SAFETY: libwebp receives the exact borrowed input extent and two
    // valid writable stack integers. It retains neither pointer.
    if unsafe { WebPGetInfo(bytes.as_ptr(), bytes.len(), &mut width, &mut height) } == 0 {
        return Err("Malformed WebP header".into());
    }
    if width <= 0 || height <= 0 {
        return Err("Invalid WebP dimensions".into());
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .filter(|n| *n <= MAX_PIXELS)
        .ok_or("WebP decode budget exceeded")?;
    let stride = width.checked_mul(4).ok_or("Invalid WebP stride")?;
    let mut rgba = vec![0u8; pixels * 4];
    // SAFETY: output allocation covers every decoded row of known stride;
    // input/output are disjoint, lengths exact, and both live for the call.
    let result = unsafe {
        WebPDecodeRGBAInto(
            bytes.as_ptr(),
            bytes.len(),
            rgba.as_mut_ptr(),
            rgba.len(),
            stride,
        )
    };
    if result.is_null() || result != rgba.as_mut_ptr() {
        return Err("WebP decode failed".into());
    }
    Ok((width, height, rgba))
}
pub fn texture(path: &Path) -> Result<gdk::MemoryTexture, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_INPUT as u64 {
        return Err("WebP file exceeds bound".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (w, h, rgba) = decode(&bytes)?;
    Ok(gdk::MemoryTexture::new(
        w,
        h,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(rgba),
        w as usize * 4,
    ))
}
