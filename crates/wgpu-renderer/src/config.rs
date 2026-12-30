//! GPU-independent renderer configuration and frame metadata.
//!
//! Keeping these types free of `wgpu` state lets every limit and shape rule be
//! unit tested without a GPU or display server.

use serde::Serialize;

use crate::RendererError;

/// Effective main directional-light intensity used by the bundled dark theme.
pub const DEFAULT_LIGHT_STRENGTH: f32 = 10.0;
/// The UI light multiplier is 0.1..=2.0; with the brightest theme baseline 14,
/// the maximum effective directional strength is 28.
pub const MIN_LIGHT_STRENGTH: f32 = 0.1;
pub const MAX_LIGHT_STRENGTH: f32 = 28.0;

/// Bounded, validated parameters for one offscreen render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RendererConfig {
    pub width: u32,
    pub height: u32,
    /// Maximum number of frames retained by a caller; the renderer itself keeps
    /// only the latest frame, but the bound is part of the public contract.
    pub max_frames: usize,
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            max_frames: 4,
        }
    }
}

impl RendererConfig {
    pub const MIN_DIMENSION: u32 = 16;
    pub const MAX_DIMENSION: u32 = 4096;
    pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
    pub const PIXEL_BYTES: u32 = 4;

    /// Reject dimensions that would create unbounded GPU allocations or a
    /// readback buffer larger than the documented frame cap.
    pub fn validate(&self) -> Result<(), RendererError> {
        if !(Self::MIN_DIMENSION..=Self::MAX_DIMENSION).contains(&self.width) {
            return Err(RendererError::InvalidConfig(format!(
                "width {} outside {}..={}",
                self.width,
                Self::MIN_DIMENSION,
                Self::MAX_DIMENSION
            )));
        }
        if !(Self::MIN_DIMENSION..=Self::MAX_DIMENSION).contains(&self.height) {
            return Err(RendererError::InvalidConfig(format!(
                "height {} outside {}..={}",
                self.height,
                Self::MIN_DIMENSION,
                Self::MAX_DIMENSION
            )));
        }
        if self.frame_bytes() > Self::MAX_FRAME_BYTES {
            return Err(RendererError::InvalidConfig(format!(
                "frame {} bytes exceeds {}",
                self.frame_bytes(),
                Self::MAX_FRAME_BYTES
            )));
        }
        if self.max_frames == 0 || self.max_frames > 64 {
            return Err(RendererError::InvalidConfig(format!(
                "max_frames {} outside 1..=64",
                self.max_frames
            )));
        }
        Ok(())
    }

    /// Exact number of RGBA bytes in one uncompressed frame.
    pub fn frame_bytes(&self) -> usize {
        (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(Self::PIXEL_BYTES as usize)
    }
}

/// Description of one rendered frame. No pixel data: safe to log or publish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrameInfo {
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
    pub byte_len: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let config = RendererConfig::default();
        assert_eq!(config.validate(), Ok(()));
        assert_eq!(config.frame_bytes(), 512 * 512 * 4);
    }

    #[test]
    fn rejects_tiny_huge_and_zero_frame_configs() {
        let mut config = RendererConfig::default();
        for (width, height, max_frames) in [
            (0, 512, 4),
            (512, 15, 4),
            (4097, 512, 4),
            (512, 512, 0),
            (512, 512, 65),
            (4096, 4096, 4),
        ] {
            config.width = width;
            config.height = height;
            config.max_frames = max_frames;
            assert!(
                config.validate().is_err(),
                "accepted {width}x{height}/{max_frames}"
            );
        }
    }

    #[test]
    fn frame_bytes_uses_saturating_arithmetic() {
        let config = RendererConfig {
            width: u32::MAX,
            height: u32::MAX,
            max_frames: 1,
        };
        assert_eq!(config.frame_bytes(), usize::MAX);
        assert!(config.validate().is_err());
    }
}
