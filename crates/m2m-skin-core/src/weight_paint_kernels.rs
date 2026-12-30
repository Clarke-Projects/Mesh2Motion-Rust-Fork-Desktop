//! Raw numerical kernels for the row223 StepWeightPainting numerical
//! picker/heatmap policy.
//!
//! Pure f64 arithmetic mirrored bit-exactly from the frozen oracle
//! `tests/fixtures/step_weight_paint_oracle_flat.tsv` (converted from
//! `step_weight_paint_oracle_frozen.json`, captured by running the ACTUAL
//! private/module functions of `StepWeightPainting.ts`). The Three-bound
//! shell (Intersection / SkinnedMesh attribute access / worldToLocal /
//! skeleton.bones / color-attribute writes) stays in the TypeScript host;
//! only the bounded decision arithmetic lives here.
//!
//! Source quirks are preserved from the frozen behavior, NOT inferred from
//! comments:
//! - ordered f64 accumulation in `vertex_weight` (0.4 + 0.2 = 0.6000000000000001)
//! - NaN comparison propagation (`NaN <= x` is false, so a NaN slot is not
//!   skipped and poisons `best_weight` until a real weight replaces it)
//! - zero / negative / negative-zero weights skipped in the picker (strict `>`)
//! - nearest-corner ties resolve to the earliest corner (strict `<`, a/b/c order)
//! - Blender ramp with fixed alpha 0.9; NaN weight -> (1, NaN, 0, 0.9)
//!
//! `unsafe_code` is forbidden crate-wide; these are total, allocation-light
//! functions. No scene mutation, no WASM, no live-route change.
use std::collections::HashSet;

/// Ordered sum of the skin weights bound to `bone_index` at `vertex_index`
/// (four slots per vertex).
///
/// Mirrors `StepWeightPainting.vertex_weight`: `bone_index < 0` yields `0`;
/// otherwise slots `0..4` are visited **in order** and `skin_weights` is
/// accumulated wherever `skin_indices[vertex*4 + slot] === bone_index`.
/// Strict equality on the index; the accumulation order is part of the
/// contract (float addition is not associative). Out-of-range slots never
/// match (TypeScript `undefined === bone_index` is false); a matched slot
/// whose weight is out of range contributes `NaN` (TypeScript `undefined`).
pub fn vertex_weight(
    skin_indices: &[f64],
    skin_weights: &[f64],
    vertex_index: usize,
    bone_index: f64,
) -> f64 {
    if bone_index < 0.0 {
        return 0.0;
    }
    let mut weight = 0.0f64;
    for slot in 0..4usize {
        let idx = vertex_index.saturating_mul(4).saturating_add(slot);
        let matched = idx < skin_indices.len() && skin_indices[idx] == bone_index;
        if matched {
            weight += skin_weights.get(idx).copied().unwrap_or(f64::NAN);
        }
    }
    weight
}

/// Index of the triangle corner (0 = a, 1 = b, 2 = c) nearest `point` by
/// **squared** distance (no square root, matching the source).
///
/// Strict `<` with a/b/c iteration order means equidistant corners resolve
/// to the earliest corner. All-NaN distances leave corner `a` (index 0)
/// selected, mirroring the TypeScript `closest_vertex = face.a` init with an
/// `Infinity` sentinel (NaN never satisfies `<`).
pub fn nearest_corner(corners: &[[f64; 3]; 3], point: &[f64; 3]) -> usize {
    let mut closest_distance = f64::INFINITY;
    let mut closest = 0usize;
    for (i, c) in corners.iter().enumerate() {
        let dx = c[0] - point[0];
        let dy = c[1] - point[1];
        let dz = c[2] - point[2];
        let distance = dx * dx + dy * dy + dz * dz;
        if distance < closest_distance {
            closest_distance = distance;
            closest = i;
        }
    }
    closest
}

/// Bone picked at a surface point: the nearest source-geometry triangle
/// corner, then the strongest **selectable** bone slot at that corner's
/// vertex.
///
/// Mirrors the decision core of `StepWeightPainting.bone_name_at_intersection`
/// (the TypeScript host extracts `positions`/`skinIndex`/`skinWeight` from the
/// SkinnedMesh, resolves `skeleton.bones[skin_index].name`, and supplies the
/// selectable bone-name set). Slot semantics, in order:
/// - an out-of-range weight is JS undefined (NaN-like comparison), so a valid observed bone may qualify; an out-of-range bone index cannot qualify.
/// - `weight` must be **strictly greater** than `best_weight` (which starts at
///   `0`), so zero, negative and negative-zero weights are skipped;
/// - NaN is *not* skipped (`NaN <= best_weight` is false) and sets
///   `best_weight = NaN`, which makes every later `weight <= NaN` false too —
///   the last eligible slot therefore wins; this reproduces the source's
///   comparison-propagation quirk exactly;
/// - the slot's bone must resolve (`bones[skin_index]`) and be in `selectable`;
/// - the first eligible slot wins ties (strict `>` never re-takes an equal best).
///
/// Returns `None` when no bone qualifies. Out-of-range vertices yield `None`
/// (every slot's weight/bone is out of range).
pub fn pick_bone_name(
    positions: &[[f64; 3]],
    skin_indices: &[f64],
    skin_weights: &[f64],
    face: (usize, usize, usize),
    point: &[f64; 3],
    bones: &[Option<&str>],
    selectable: &HashSet<&str>,
) -> Option<String> {
    let face_verts = [face.0, face.1, face.2];
    let mut corners = [[0.0f64; 3]; 3];
    for (i, &v) in face_verts.iter().enumerate() {
        corners[i] = positions.get(v).copied().unwrap_or([f64::NAN; 3]);
    }
    let vertex = face_verts[nearest_corner(&corners, point)];

    let mut observed = [None; 4];
    let mut weights = [f64::NAN; 4];
    let mut eligible = [false; 4];
    for slot in 0..4 {
        let idx = vertex.saturating_mul(4).saturating_add(slot);
        // Missing JS weight is undefined: comparisons against it are NaN-like.
        weights[slot] = skin_weights.get(idx).copied().unwrap_or(f64::NAN);
        let Some(&bone_index) = skin_indices.get(idx) else {
            continue;
        };
        // JS array lookup does NOT truncate fractional or saturate infinite indices.
        if !bone_index.is_finite() || bone_index < 0.0 || bone_index.fract() != 0.0 {
            continue;
        }
        let name = bones.get(bone_index as usize).copied().flatten();
        if let Some(name) = name {
            observed[slot] = Some(name);
            eligible[slot] = selectable.contains(name);
        }
    }
    pick_observed_slot(&weights, &eligible).and_then(|slot| observed[slot].map(str::to_owned))
}

/// Actual host Bone identity/selection membership is observed for each slot.
/// Rust owns strongest-slot ordering and NaN comparison semantics.
pub fn pick_observed_slot(weights: &[f64; 4], eligible: &[bool; 4]) -> Option<usize> {
    let mut best = None;
    let mut best_weight = 0.0;
    for slot in 0..4 {
        let weight = weights[slot];
        if weight <= best_weight || !eligible[slot] {
            continue;
        }
        best = Some(slot);
        best_weight = weight;
    }
    best
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeatSide {
    None,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct HeatSelection {
    pub center: f64,
    pub side: HeatSide,
    pub mirror: bool,
    pub selected: f64,
    pub mirrored: f64,
}
/// The exact observed source X and actual morph-aware bounds center determine
/// side choice before the existing ordered sum and color ramp.
pub fn observed_heat_color(
    x: f64,
    selection: HeatSelection,
    joints: &[f64; 4],
    weights: &[f64; 4],
) -> [f64; 4] {
    let offset = x - selection.center;
    let bone = if selection.mirror
        && ((selection.side == HeatSide::Left && offset < 0.0)
            || (selection.side == HeatSide::Right && offset > 0.0))
    {
        selection.mirrored
    } else {
        selection.selected
    };
    weight_color_ramp(vertex_weight(joints, weights, 0, bone))
}

/// Blender heatmap color for a skin weight (from `write_weight_color`).
///
/// Clamps to `[0, 1]` (NaN survives the clamp), then walks the ramp
/// blue -> cyan -> green -> yellow -> red at `0 / 0.25 / 0.5 / 0.75 / 1`
/// using strict `<` branch boundaries, with alpha fixed at `0.9`. A NaN
/// weight yields `(1, NaN, 0, 0.9)`: every `t < x` test is false, so control
/// falls through to the final branch. Returns `[red, green, blue, alpha]`.
pub fn weight_color_ramp(weight: f64) -> [f64; 4] {
    // TypeScript: t = Math.min(1, Math.max(0, weight)); NaN passes through both.
    // NOTE: deliberately NOT f64::clamp — Rust's clamp preserves -0, but the
    // source's Math.max(0, -0) normalizes -0 to +0 (verified: bits 0000...), so
    // clamp would diverge on a -0 weight. The explicit form matches the source.
    #[allow(clippy::manual_clamp)]
    let t = if weight.is_nan() {
        f64::NAN
    } else if weight <= 0.0 {
        0.0
    } else if weight > 1.0 {
        1.0
    } else {
        weight
    };

    let (red, green, blue);
    if t < 0.25 {
        red = 0.0;
        green = t / 0.25;
        blue = 1.0;
    } else if t < 0.5 {
        red = 0.0;
        green = 1.0;
        blue = 1.0 - (t - 0.25) / 0.25;
    } else if t < 0.75 {
        red = (t - 0.5) / 0.25;
        green = 1.0;
        blue = 0.0;
    } else {
        red = 1.0;
        green = 1.0 - (t - 0.75) / 0.25;
        blue = 0.0;
    }
    [red, green, blue, 0.9]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_weight_guards_and_order() {
        // bone_index < 0 -> 0
        assert_eq!(vertex_weight(&[0.0, 1.0], &[0.5, 0.5], 0, -1.0), 0.0);
        // ordered accumulation is part of the contract
        let s = vertex_weight(&[0.0, 0.0], &[0.4, 0.2], 0, 0.0);
        assert_eq!(s.to_bits(), (0.4f64 + 0.2).to_bits());
    }

    #[test]
    fn ramp_endpoints_and_nan() {
        assert_eq!(weight_color_ramp(0.0), [0.0, 0.0, 1.0, 0.9]);
        assert_eq!(weight_color_ramp(1.0), [1.0, 0.0, 0.0, 0.9]);
        assert_eq!(weight_color_ramp(-5.0), [0.0, 0.0, 1.0, 0.9]);
        assert_eq!(weight_color_ramp(5.0), [1.0, 0.0, 0.0, 0.9]);
        let n = weight_color_ramp(f64::NAN);
        assert_eq!(n[0], 1.0);
        assert!(n[1].is_nan());
        assert_eq!(n[2], 0.0);
        assert_eq!(n[3], 0.9);
    }

    #[test]
    fn nearest_corner_ties_to_first() {
        let corners = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        // point x=1 is equidistant from a(0) and b(2); strict `<` keeps the first.
        assert_eq!(nearest_corner(&corners, &[1.0, 0.0, 0.0]), 0); // tie a/b -> a
                                                                   // point x=3 is ALSO equidistant from b(2) and c(4) -> resolves to b, not c.
        assert_eq!(nearest_corner(&corners, &[3.0, 0.0, 0.0]), 1); // tie b/c -> b
                                                                   // a strict c-nearest point still selects c.
        assert_eq!(nearest_corner(&corners, &[3.5, 0.0, 0.0]), 2); // c strictly nearest
    }

    /// Empirically verified against the real TypeScript (see the row223 deep
    /// bug hunt): `Math.max(0, -0) === +0`, so the source clamp normalizes
    /// -0 -> +0 and NO kernel can emit -0. JSON additionally serializes -0 as
    /// 0, so the frozen oracle carries no -0 at all. These tests pin that our
    /// kernels reproduce that exactly: -0 inputs behave bit-identically to +0
    /// and never produce a -0 output. Compared via to_bits because `==` treats
    /// -0 and +0 as equal and would mask a sign flip.
    #[test]
    fn negative_zero_never_flips_a_value() {
        // vertex_weight: +0 + (-0) = +0 (IEEE round-to-nearest). All -0 weights
        // sum to +0 with the same bits as all +0 weights.
        let si = [0.0, 1.0, 2.0, 3.0];
        let neg = vertex_weight(&si, &[-0.0, -0.0, -0.0, -0.0], 0, 0.0);
        let pos = vertex_weight(&si, &[0.0, 0.0, 0.0, 0.0], 0, 0.0);
        assert_eq!(
            neg.to_bits(),
            pos.to_bits(),
            "-0 and +0 weights must sum identically"
        );
        assert_eq!(
            neg.to_bits(),
            0.0f64.to_bits(),
            "sum of -0 weights must be +0, not -0"
        );
        // A -0 addend inside a real accumulation must not perturb the result.
        let mix = [0.0, 0.0, 1.0, 1.0];
        let mix_neg = vertex_weight(&mix, &[-0.0, 0.5, 0.0, 0.0], 0, 0.0);
        let mix_pos = vertex_weight(&mix, &[0.0, 0.5, 0.0, 0.0], 0, 0.0);
        assert_eq!(mix_neg.to_bits(), mix_pos.to_bits());
        assert_eq!(mix_neg.to_bits(), 0.5f64.to_bits());

        // weight_color_ramp: TS clamp yields t=+0 for weight=-0, so
        // green = (+0)/0.25 = +0 (never -0). Channel-wise bit comparison.
        let rn = weight_color_ramp(-0.0);
        let rp = weight_color_ramp(0.0);
        for i in 0..4 {
            assert_eq!(
                rn[i].to_bits(),
                rp[i].to_bits(),
                "ramp(-0) vs ramp(+0) channel {i}"
            );
        }
        assert_eq!(
            rn[1].to_bits(),
            0.0f64.to_bits(),
            "ramp(-0) green must be +0 bits"
        );

        // pick_bone_name: a -0 weight is skipped exactly like +0 (strict `>`
        // over best_weight starting at 0), so a selectable bone sitting in a
        // -0 slot is NOT selected.
        let mut sel = std::collections::HashSet::new();
        sel.insert("bone_0");
        sel.insert("bone_1");
        let positions = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let got = pick_bone_name(
            &positions,
            &[0.0, 1.0, 2.0, 3.0],
            &[-0.0, -0.0, 0.0, 0.0],
            (0, 1, 2),
            &[0.0, 0.0, 0.0],
            &[
                Some("bone_0"),
                Some("bone_1"),
                Some("bone_2"),
                Some("bone_3"),
            ],
            &sel,
        );
        assert_eq!(got, None, "-0 weights must be skipped (no bone selected)");
    }
}
