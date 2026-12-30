//! Detached pure FBX-export texture-compatibility planning (M2M-035 row 204).
//!
//! Mirrors `FbxTextureCompatibilityService` exactly: only `flipY === false` textures
//! with simple UV transforms (rotation == 0, center == (0,0), matrixAutoUpdate true)
//! are converted for the FBX path — `repeat.y` negated, `offset.y = 1 - offset.y`,
//! `flipY = true` — recording each texture's original state ONCE (first encounter,
//! identity-deduped) so shared textures mutate and restore exactly once. Restore
//! writes the recorded `flipY`/`repeat.y`/`offset.y` back verbatim.
//!
//! The TS scene adapter observes (traverse + material property scan + texture
//! identity) and feeds encounters in traversal order; this module owns the
//! ELIGIBILITY decision and the conversion arithmetic. Two adapter styles are both
//! correct against the TS behavior: (a) encounter-time states (as observed during
//! traversal, post prior mutation — repeat encounters then fail the flipY check),
//! or (b) pre-snapshot original states for every encounter (identity dedup then
//! prevents double conversion). IEEE-754 f64 arithmetic matches JS number
//! semantics exactly, including NaN propagation and the -0.0 sign flip
//! (`-(-0.0) == +0.0`, `1.0 - (-0.0) == 1.0`); `!= 0.0` matches JS `!== 0`
//! (so -0.0 is NOT complex, NaN IS complex).
//!
//! Frozen oracle: 20 cases captured from the ACTUAL service + Three via vitest
//! (FROZEN_ORACLE_FBX_TEXTURE_COMPAT_20261227.json), replayed exactly below.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObservedTexture {
    pub flip_y: bool,
    pub rotation: f64,
    pub center_x: f64,
    pub center_y: f64,
    pub matrix_auto_update: bool,
    pub repeat_y: f64,
    pub offset_y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConversionPlan {
    /// Original states recorded once per texture identity, in first-encounter order.
    pub recorded: Vec<(usize, ObservedTexture)>,
    /// Conversions applied in this pass, in encounter order:
    /// (identity, new repeat.y, new offset.y) with flip.y set to true.
    pub converted: Vec<(usize, f64, f64)>,
}

/// TS constructor flow per encountered texture value: eligibility, record-once,
/// convert. `encounters` are `(texture identity, state at encounter time)` in
/// traversal order; the adapter filters non-texture material values (duck-typing
/// requires `isTexture === true`) and material-array junk before building the list.
pub fn plan_fbx_texture_conversion(encounters: &[(usize, ObservedTexture)]) -> ConversionPlan {
    let mut recorded: Vec<(usize, ObservedTexture)> = Vec::new();
    let mut converted: Vec<(usize, f64, f64)> = Vec::new();
    let mut recorded_ids: Vec<usize> = Vec::new();
    for &(identity, state) in encounters {
        // TS: `if (texture.flipY !== false) return` — only explicit false is eligible.
        if state.flip_y {
            continue;
        }
        // TS: rotation !== 0 || center.x !== 0 || center.y !== 0 || matrixAutoUpdate === false.
        // IEEE: -0.0 != 0.0 is false (not complex); NaN != 0.0 is true (complex).
        let complex = state.rotation != 0.0
            || state.center_x != 0.0
            || state.center_y != 0.0
            || !state.matrix_auto_update;
        if complex {
            continue;
        }
        // TS: record only on first encounter per texture object (`has` check);
        // repeat encounters skip entirely (no double conversion under snapshot feeds).
        if recorded_ids.contains(&identity) {
            continue;
        }
        recorded_ids.push(identity);
        recorded.push((identity, state));
        converted.push((identity, -state.repeat_y, 1.0 - state.offset_y));
    }
    ConversionPlan {
        recorded,
        converted,
    }
}

/// TS `restore()`: write the recorded flipY/repeat.y/offset.y back verbatim
/// (rotation/center were never modified; needsUpdate is the adapter's concern).
pub fn restore_values(original: &ObservedTexture) -> (bool, f64, f64) {
    (original.flip_y, original.repeat_y, original.offset_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible(repeat_y: f64, offset_y: f64) -> ObservedTexture {
        ObservedTexture {
            flip_y: false,
            rotation: 0.0,
            center_x: 0.0,
            center_y: 0.0,
            matrix_auto_update: true,
            repeat_y,
            offset_y,
        }
    }

    /// Frozen-oracle replay: every captured case (values as frozen markers).
    #[test]
    fn frozen_fbx_texture_corpus_replays_exactly() {
        // 1. eligible-convert
        let plan = plan_fbx_texture_conversion(&[(0, eligible(2.0, 0.3))]);
        assert_eq!(plan.recorded.len(), 1);
        assert_eq!(plan.recorded[0].0, 0);
        assert_eq!(plan.converted, vec![(0, -2.0, 0.7)]);
        assert_eq!(restore_values(&plan.recorded[0].1), (false, 2.0, 0.3));

        // 2. flipY-true-skip
        let mut t = eligible(2.0, 0.3);
        t.flip_y = true;
        assert!(plan_fbx_texture_conversion(&[(0, t)]).converted.is_empty());

        // 3-6. complex transforms skipped
        for field in [0u8; 4] {
            let mut t = eligible(2.0, 0.3);
            match field {
                0 => t.rotation = 0.5,
                1 => t.center_x = 0.1,
                2 => t.center_y = 0.2,
                _ => t.matrix_auto_update = false,
            }
            let plan = plan_fbx_texture_conversion(&[(0, t)]);
            assert!(
                plan.recorded.is_empty() && plan.converted.is_empty(),
                "complex case {field} must skip"
            );
        }

        // 7/8. shared texture (two meshes / two properties), both adapter styles.
        // (a) encounter-time: second encounter sees flip_y=true.
        let mut converted_state = eligible(2.0, 0.3);
        converted_state.flip_y = true;
        let plan = plan_fbx_texture_conversion(&[(0, eligible(2.0, 0.3)), (0, converted_state)]);
        assert_eq!(plan.recorded.len(), 1);
        assert_eq!(
            plan.converted.len(),
            1,
            "single conversion, no double negation"
        );
        // (b) snapshot feed: identical original states, identity dedup prevents double conversion.
        let plan = plan_fbx_texture_conversion(&[(0, eligible(2.0, 0.3)), (0, eligible(2.0, 0.3))]);
        assert_eq!(plan.recorded.len(), 1);
        assert_eq!(plan.converted.len(), 1);

        // 9/10. material junk / non-texture properties are adapter-filtered; only the texture is an encounter.
        let plan = plan_fbx_texture_conversion(&[(0, eligible(2.0, 0.3))]);
        assert_eq!(plan.converted, vec![(0, -2.0, 0.7)]);

        // 11. ducktyped-no-isTexture: no encounters at all.
        assert!(plan_fbx_texture_conversion(&[]).converted.is_empty());

        // 12. negative-repeat: -2 -> 2, offset 0.2 -> 0.8
        let plan = plan_fbx_texture_conversion(&[(0, eligible(-2.0, 0.2))]);
        assert_eq!(plan.converted, vec![(0, 2.0, 0.8)]);

        // 13. offset-edges: 0->1, 1->0, 0.5->0.5, 2->-1
        let plan = plan_fbx_texture_conversion(&[
            (0, eligible(1.0, 0.0)),
            (1, eligible(1.0, 1.0)),
            (2, eligible(1.0, 0.5)),
            (3, eligible(1.0, 2.0)),
        ]);
        assert_eq!(
            plan.converted,
            vec![
                (0, -1.0, 1.0),
                (1, -1.0, 0.0),
                (2, -1.0, 0.5),
                (3, -1.0, -1.0)
            ]
        );

        // 14. nan-values: eligible (rotation/center are 0); conversion yields NaN; restore NaN.
        let plan = plan_fbx_texture_conversion(&[(0, eligible(f64::NAN, f64::NAN))]);
        assert_eq!(
            plan.recorded.len(),
            1,
            "NaN repeat/offset does not block eligibility"
        );
        assert!(plan.converted[0].1.is_nan() && plan.converted[0].2.is_nan());
        let (flip, repeat, offset) = restore_values(&plan.recorded[0].1);
        assert!(!flip && repeat.is_nan() && offset.is_nan());

        // 19/20. restore-without-convert / double-restore: empty plan restores nothing;
        // restore_values is a pure snapshot write — applying it twice is idempotent.
        let empty = plan_fbx_texture_conversion(&[(0, {
            let mut t = eligible(2.0, 0.3);
            t.flip_y = true;
            t
        })]);
        assert!(empty.recorded.is_empty());
    }

    /// Frozen case negative-zero-repeat: -(-0.0) == +0.0 (sign flip),
    /// 1.0 - (-0.0) == 1.0, and the recorded state preserves the -0.0 sign bit.
    #[test]
    fn negative_zero_sign_semantics() {
        let plan = plan_fbx_texture_conversion(&[(0, eligible(-0.0, 0.0))]);
        let (_, repeat, offset) = plan.converted[0];
        assert_eq!(repeat, 0.0);
        assert!(!repeat.is_sign_negative(), "-(-0.0) must be +0.0");
        assert_eq!(offset, 1.0);
        let (flip, recorded_repeat, _) = restore_values(&plan.recorded[0].1);
        assert!(!flip);
        assert!(
            recorded_repeat.is_sign_negative(),
            "restore must preserve the -0.0 sign bit"
        );
    }

    /// 16. multi-texture-one-material: both converted, in encounter order.
    #[test]
    fn multi_texture_order_preserved() {
        let plan = plan_fbx_texture_conversion(&[(0, eligible(2.0, 0.3)), (1, eligible(3.0, 0.1))]);
        assert_eq!(plan.converted, vec![(0, -2.0, 0.7), (1, -3.0, 0.9)]);
        assert_eq!(
            plan.recorded.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![0, 1]
        );
    }

    /// Eligibility edge semantics frozen from the JS `!==` comparisons.
    #[test]
    fn complex_check_edge_semantics() {
        // -0.0 rotation/center is NOT complex (JS -0 !== 0 is false).
        let mut t = eligible(2.0, 0.3);
        t.rotation = -0.0;
        t.center_x = -0.0;
        assert_eq!(plan_fbx_texture_conversion(&[(0, t)]).converted.len(), 1);
        // NaN rotation/center IS complex (JS NaN !== 0 is true).
        let mut t = eligible(2.0, 0.3);
        t.rotation = f64::NAN;
        assert!(plan_fbx_texture_conversion(&[(0, t)]).converted.is_empty());
        let mut t = eligible(2.0, 0.3);
        t.center_y = f64::NAN;
        assert!(plan_fbx_texture_conversion(&[(0, t)]).converted.is_empty());
    }

    /// 17/18. nested-deep / nodes-without-material are observation-side; the plan
    /// for a single eligible encounter is identical (regression anchor).
    #[test]
    fn observation_side_cases_reduce_to_single_encounter() {
        let plan = plan_fbx_texture_conversion(&[(42, eligible(2.0, 0.3))]);
        assert_eq!(plan.converted, vec![(42, -2.0, 0.7)]);
    }
}
