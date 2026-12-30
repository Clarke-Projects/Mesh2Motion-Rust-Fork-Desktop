//! Bounded scene-input validation, kept independent of GPU state.

use crate::RendererError;

pub const MAX_VERTICES: usize = 1_000_000;
pub const MAX_INDICES: usize = 3_000_000;
pub const MAX_BONES: usize = 256;

/// Validate before uploading geometry or skinning data to the GPU.
pub fn validate_mesh(vertices: usize, indices: usize, bones: usize) -> Result<(), RendererError> {
    if vertices > MAX_VERTICES {
        return Err(RendererError::InvalidScene(format!(
            "{vertices} vertices exceeds {MAX_VERTICES}"
        )));
    }
    if indices > MAX_INDICES || !indices.is_multiple_of(3) {
        return Err(RendererError::InvalidScene(format!(
            "index count {indices} must be a multiple of 3 and <= {MAX_INDICES}"
        )));
    }
    if bones > MAX_BONES {
        return Err(RendererError::InvalidScene(format!(
            "{bones} bones exceeds {MAX_BONES}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_small_triangle() {
        assert_eq!(validate_mesh(3, 3, 0), Ok(()));
    }

    #[test]
    fn rejects_unbounded_and_malformed_meshes() {
        assert!(validate_mesh(MAX_VERTICES + 1, 3, 0).is_err());
        assert!(validate_mesh(3, MAX_INDICES + 1, 0).is_err());
        assert!(validate_mesh(3, 4, 0).is_err());
        assert!(validate_mesh(3, 3, MAX_BONES + 1).is_err());
    }
}
