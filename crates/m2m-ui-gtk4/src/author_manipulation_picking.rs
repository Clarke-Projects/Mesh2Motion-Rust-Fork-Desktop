//! Bone picking (click-select) — exact port of the New Animation workspace picker.
//!
//! Source: `newAnimationWorkspace.ts` @ 137b697 — `pick_bone` (246-266), the
//! `pointerdown` guard (333-340), and root rejection (338). Projection uses
//! `Vector3.project(camera)` = `applyMatrix4(matrixWorldInverse)` then
//! `applyMatrix4(projectionMatrix)`, each with `applyMatrix4`'s perspective divide
//! `w = 1/(e[3]x+e[7]y+e[11]z+e[15])` (Vector3.js:450-462) — NO guard, so w=0 yields
//! +/-Infinity/NaN exactly as JS/IEEE and the source keeps comparing them.
//!
//! Matrices are column-major `[f64; 16]` in `THREE.Matrix4.elements` layout
//! (element row `r`, column `c` = `m[c*4 + r]`) — the same layout as skeleton-edit
//! `Mat4.0`, which is what the accepted native frame supplies at integration.

use super::trs::Vec3;

/// Column-major 4x4, `THREE.Matrix4.elements` layout.
pub type Mat4x4 = [f64; 16];

/// `Vector3.applyMatrix4` (Vector3.js:450-462): affine+perspective transform with the
/// `w = 1/(...)` divide. Plain f64 reproduces JS/IEEE degeneracy exactly (no guard).
#[inline]
pub fn apply_matrix4(m: Mat4x4, v: Vec3) -> Vec3 {
    let (x, y, z) = (v[0], v[1], v[2]);
    let w = 1.0 / (m[3] * x + m[7] * y + m[11] * z + m[15]);
    [
        (m[0] * x + m[4] * y + m[8] * z + m[12]) * w,
        (m[1] * x + m[5] * y + m[9] * z + m[13]) * w,
        (m[2] * x + m[6] * y + m[10] * z + m[14]) * w,
    ]
}

/// `bone.getWorldPosition().project(camera)` — world -> view (affine) -> NDC. Returns the
/// NDC xyz; `.x`/`.y` are what the picker compares. Behind-camera points (w<0) still get
/// divided (the source applies no clip filter), matching JS Infinity/NaN behavior.
pub fn project_to_ndc(world: Vec3, view: &Mat4x4, projection: &Mat4x4) -> Vec3 {
    let view_p = apply_matrix4(*view, world);
    apply_matrix4(*projection, view_p)
}

/// Pointer event -> NDC via the canvas rect (pick_bone 250-253). `None` when the rect is
/// degenerate (`width <= 0 || height <= 0`), matching the source's early return.
#[allow(clippy::too_many_arguments)]
pub fn pointer_to_ndc(
    client_x: f64,
    client_y: f64,
    rect_left: f64,
    rect_top: f64,
    rect_width: f64,
    rect_height: f64,
) -> Option<[f64; 2]> {
    if rect_width <= 0.0 || rect_height <= 0.0 {
        return None;
    }
    Some([
        ((client_x - rect_left) / rect_width) * 2.0 - 1.0,
        -((client_y - rect_top) / rect_height) * 2.0 + 1.0,
    ])
}

/// Selection core (pick_bone 254-265): nearest bone NDC within `hover_distance`, STRICT
/// `<` so the FIRST index wins ties. `bone_ndc` are already-projected NDC positions.
/// Returns the index, or `None` if nothing is within threshold. Root is NOT excluded here
/// — the source rejects root only in the pointerdown caller (see `rejects_root`).
pub fn pick_bone_from_ndc(bone_ndc: &[[f64; 3]], pointer: [f64; 2], hover_distance: f64) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_distance = f64::INFINITY;
    for (index, p) in bone_ndc.iter().enumerate() {
        let dx = pointer[0] - p[0];
        let dy = pointer[1] - p[1];
        // Vector2.distanceTo (2D Euclidean); z of the projection is ignored by the source.
        let distance = (dx * dx + dy * dy).sqrt();
        if distance < best_distance {
            best_distance = distance;
            best = Some(index);
        }
    }
    // Source: `if (best === null || best_distance > hover_distance) return null`
    // -> accept iff best_distance <= hover_distance (boundary is inclusive).
    match best {
        Some(i) if best_distance <= hover_distance => Some(i),
        _ => None,
    }
}

/// Root rejection (pointerdown 338): the closest bone is rejected entirely when named
/// 'root' — NO fallback to the next-nearest. Mirrors `picked.bone.name === 'root'`.
pub fn rejects_root(bone_names: &[&str], index: usize) -> bool {
    bone_names.get(index).map(|n| *n == "root").unwrap_or(false)
}

/// Full pick: pointer pixels + canvas rect + camera matrices -> nearest bone index within
/// the hover threshold (root NOT yet rejected; the caller applies `rejects_root`). Mirrors
/// `pick_bone` (246-266) end to end.
#[allow(clippy::too_many_arguments)]
pub fn pick_bone(
    bone_world: &[Vec3],
    client_x: f64,
    client_y: f64,
    rect_left: f64,
    rect_top: f64,
    rect_width: f64,
    rect_height: f64,
    view: &Mat4x4,
    projection: &Mat4x4,
    hover_distance: f64,
) -> Option<usize> {
    let pointer = pointer_to_ndc(client_x, client_y, rect_left, rect_top, rect_width, rect_height)?;
    let bone_ndc: Vec<[f64; 3]> = bone_world
        .iter()
        .map(|w| project_to_ndc(*w, view, projection))
        .collect();
    pick_bone_from_ndc(&bone_ndc, pointer, hover_distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }
    fn approx3(a: Vec3, b: Vec3) -> bool {
        approx(a[0], b[0]) && approx(a[1], b[1]) && approx(a[2], b[2])
    }

    const IDENTITY: Mat4x4 = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];

    #[test]
    fn apply_matrix4_identity_passthrough() {
        assert!(approx3(apply_matrix4(IDENTITY, [1.0, 2.0, 3.0]), [1.0, 2.0, 3.0]));
    }

    #[test]
    fn apply_matrix4_perspective_divide() {
        // column-major m with m[11] = -1, m[15] = 0 -> w_denom = -z; identity xyz.
        // (2, 4, -2): w_denom = 2 -> w = 0.5 -> out = (1, 2, 0).
        let m: Mat4x4 = [
            1.0, 0.0, 0.0, 0.0, // col0
            0.0, 1.0, 0.0, 0.0, // col1
            0.0, 0.0, 0.0, -1.0, // col2 (m[11] = -1)
            0.0, 0.0, 0.0, 0.0, // col3 (m[15] = 0)
        ];
        assert!(approx3(apply_matrix4(m, [2.0, 4.0, -2.0]), [1.0, 2.0, 0.0]));
    }

    #[test]
    fn project_to_ndc_identity_is_world() {
        assert!(approx3(project_to_ndc([1.5, -2.0, 3.0], &IDENTITY, &IDENTITY), [1.5, -2.0, 3.0]));
    }

    #[test]
    fn pointer_to_ndc_center_and_corner() {
        // center of a 100x100 rect at origin -> (0, 0)
        let c = pointer_to_ndc(50.0, 50.0, 0.0, 0.0, 100.0, 100.0).unwrap();
        assert!(approx(c[0], 0.0) && approx(c[1], 0.0));
        // top-left -> (-1, +1); y is flipped
        let tl = pointer_to_ndc(0.0, 0.0, 0.0, 0.0, 100.0, 100.0).unwrap();
        assert!(approx(tl[0], -1.0) && approx(tl[1], 1.0));
        // bottom-right -> (+1, -1)
        let br = pointer_to_ndc(100.0, 100.0, 0.0, 0.0, 100.0, 100.0).unwrap();
        assert!(approx(br[0], 1.0) && approx(br[1], -1.0));
    }

    #[test]
    fn pointer_to_ndc_degenerate_rect_is_none() {
        assert!(pointer_to_ndc(10.0, 10.0, 0.0, 0.0, 0.0, 100.0).is_none());
        assert!(pointer_to_ndc(10.0, 10.0, 0.0, 0.0, 100.0, 0.0).is_none());
    }

    #[test]
    fn pick_nearest_within_threshold() {
        // bone0 at NDC (0,0), bone1 far at (0.9,0); pointer (0.01,0); hover 0.02 -> bone0.
        let ndc = [[0.0, 0.0, 0.0], [0.9, 0.0, 0.0]];
        assert_eq!(pick_bone_from_ndc(&ndc, [0.01, 0.0], 0.02), Some(0));
    }

    #[test]
    fn pick_beyond_threshold_is_none() {
        let ndc = [[0.5, 0.5, 0.0], [0.9, 0.0, 0.0]];
        assert_eq!(pick_bone_from_ndc(&ndc, [0.0, 0.0], 0.02), None);
    }

    #[test]
    fn pick_first_index_wins_tie() {
        // two bones equidistant (0.1) from pointer (0,0); hover 0.2; strict < keeps index 0.
        let ndc = [[0.1, 0.0, 0.0], [-0.1, 0.0, 0.0]];
        assert_eq!(pick_bone_from_ndc(&ndc, [0.0, 0.0], 0.2), Some(0));
    }

    #[test]
    fn pick_threshold_boundary_is_inclusive() {
        // distance exactly == hover -> accepted (source rejects only `> hover`).
        let ndc = [[0.02, 0.0, 0.0]];
        assert_eq!(pick_bone_from_ndc(&ndc, [0.0, 0.0], 0.02), Some(0));
    }

    #[test]
    fn root_rejection_after_nearest() {
        let names = ["root", "spine_01"];
        assert!(rejects_root(&names, 0));
        assert!(!rejects_root(&names, 1));
        // out-of-range index -> false (no panic)
        assert!(!rejects_root(&names, 5));
    }

    #[test]
    fn full_pick_end_to_end_identity_camera() {
        // identity view+projection: NDC == world. Two bones at world (0,0,0) and (5,0,0).
        let bones = [[0.0, 0.0, 0.0], [5.0, 0.0, 0.0]];
        // Pointer at NDC (0.01, 0) (client 50.5, 50): bone0 at NDC (0,0) is 0.01 away
        // <= hover 0.02 -> selected; bone1 at NDC (5,0) is far outside the threshold.
        let picked = pick_bone(
            &bones, 50.5, 50.0, 0.0, 0.0, 100.0, 100.0, &IDENTITY, &IDENTITY, 0.02,
        );
        assert_eq!(picked, Some(0));
    }
}