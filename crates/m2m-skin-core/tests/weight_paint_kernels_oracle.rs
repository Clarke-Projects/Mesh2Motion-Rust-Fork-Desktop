//! Bit-exact parity for the row223 StepWeightPainting numerical
//! picker/heatmap kernels against the frozen oracle captured from the ACTUAL
//! TypeScript functions.
//!
//! Fixture: `fixtures/step_weight_paint_oracle_flat.tsv` (converted from
//! `step_weight_paint_oracle_frozen.json` by `step-weight-paint-oracle-to-tsv.py`).
//! Per m2m-skin-core convention there is no serde_json here: the fixture is
//! parsed with `include_str!` + `split`, and every f64 is a 16-hex-digit
//! IEEE754 bit pattern decoded via `f64::from_bits` (as in
//! `head_weight_corrector.rs`).
//!
//! The three BNAI "invalid shape" rows (missing skinIndex attribute, null
//! face, non-SkinnedMesh object) are TypeScript-HOST guards that short-circuit
//! to null before any decision arithmetic runs; they are asserted NULL here and
//! are not fed to the kernel. The 11 remaining rows exercise the decision core.
use std::collections::HashSet;

use m2m_skin_core::weight_paint_kernels::{pick_bone_name, vertex_weight, weight_color_ramp};

const FIXTURE: &str = include_str!("fixtures/step_weight_paint_oracle_flat.tsv");

fn f64_hex(h: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(h, 16).unwrap_or_else(|e| panic!("bad hex f64 '{h}': {e}")))
}

/// Bit-exact equality; NaN compares as "is NaN" (payload is not semantically
/// meaningful — every kernel test on NaN is a comparison that must be false).
fn assert_f64(got: f64, expected: f64, ctx: &str) {
    if got.is_nan() || expected.is_nan() {
        assert!(
            got.is_nan() && expected.is_nan(),
            "{ctx}: expected NaN, got {got:?} / expected {expected:?}"
        );
    } else {
        assert_eq!(
            got.to_bits(),
            expected.to_bits(),
            "{ctx}: {got:?} != {expected:?} (not bit-exact)"
        );
    }
}

fn num_csv(s: &str) -> Vec<f64> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split(',').map(|x| x.parse::<f64>().unwrap()).collect()
}

fn hex_csv(s: &str) -> Vec<f64> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split(',').map(f64_hex).collect()
}

/// Bone roster the capture built every synthetic SkinnedMesh from
/// (`buildMesh(..., ['bone_0','bone_1','bone_2','bone_3'])`); skin indices
/// outside it resolve to `None` (undefined bone) exactly as the source does.
fn bones() -> Vec<Option<&'static str>> {
    vec![
        Some("bone_0"),
        Some("bone_1"),
        Some("bone_2"),
        Some("bone_3"),
    ]
}

#[test]
fn vertex_weight_is_bit_exact_against_the_frozen_oracle() {
    let mut n = 0;
    for line in FIXTURE.lines() {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 7 || f[0] != "VW" {
            continue;
        }
        let si = num_csv(f[2]);
        let sw = hex_csv(f[3]);
        let v: usize = f[4].parse().unwrap();
        let b: f64 = f[5].parse::<i64>().unwrap() as f64;
        let expected = f64_hex(f[6]);
        let got = vertex_weight(&si, &sw, v, b);
        assert_f64(got, expected, &format!("vertex_weight[{}]", f[1]));
        n += 1;
    }
    assert_eq!(n, 13, "vertex_weight oracle case count");
}

#[test]
fn pick_bone_name_is_bit_exact_against_the_frozen_oracle() {
    let mut decisions = 0;
    let mut host_guards = 0;
    for line in FIXTURE.lines() {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 11 || f[0] != "BNAI" {
            continue;
        }
        let label = f[1];
        let out = f[10];
        let expected: Option<String> = if out == "NULL" {
            None
        } else {
            Some(out.to_string())
        };

        if f[2].is_empty() {
            // TypeScript-host guard (missing attribute / null face / non-SkinnedMesh):
            // the host returns null before the decision kernel is reached.
            assert_eq!(
                expected, None,
                "host-guard case [{label}] must freeze to NULL"
            );
            host_guards += 1;
            continue;
        }

        let pos = hex_csv(f[2]);
        let positions: Vec<[f64; 3]> = pos.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
        let si = num_csv(f[3]);
        let sw = hex_csv(f[4]);
        let face = (
            f[5].parse::<usize>().unwrap(),
            f[6].parse::<usize>().unwrap(),
            f[7].parse::<usize>().unwrap(),
        );
        let point = hex_csv(f[8]);
        let point = [point[0], point[1], point[2]];
        let sel: HashSet<&str> = if f[9].is_empty() {
            HashSet::new()
        } else {
            f[9].split(',').collect()
        };

        let got = pick_bone_name(&positions, &si, &sw, face, &point, &bones(), &sel);
        assert_eq!(got, expected, "pick_bone_name[{label}]");
        decisions += 1;
    }
    assert_eq!(decisions, 11, "pick_bone_name decision cases");
    assert_eq!(host_guards, 3, "pick_bone_name TS-host guard cases");
}

#[test]
fn weight_color_ramp_is_bit_exact_against_the_frozen_oracle() {
    let mut n = 0;
    for line in FIXTURE.lines() {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 4 || f[0] != "RAMP" {
            continue;
        }
        let weights = hex_csv(f[2]);
        let outs: Vec<f64> = f[3].split(',').map(f64_hex).collect();
        assert_eq!(outs.len(), weights.len() * 4, "ramp output width");
        for (i, &w) in weights.iter().enumerate() {
            let got = weight_color_ramp(w);
            let base = i * 4;
            assert_f64(got[0], outs[base], &format!("ramp[{i}] red"));
            assert_f64(got[1], outs[base + 1], &format!("ramp[{i}] green"));
            assert_f64(got[2], outs[base + 2], &format!("ramp[{i}] blue"));
            assert_f64(got[3], outs[base + 3], &format!("ramp[{i}] alpha"));
            n += 1;
        }
    }
    assert_eq!(n, 12, "ramp weight count");
}

#[test]
fn oracle_coverage_is_complete() {
    let vw = FIXTURE.lines().filter(|l| l.starts_with("VW|")).count();
    let bnai = FIXTURE.lines().filter(|l| l.starts_with("BNAI|")).count();
    let ramp = FIXTURE.lines().filter(|l| l.starts_with("RAMP|")).count();
    assert_eq!(
        (vw, bnai, ramp),
        (13, 14, 1),
        "frozen oracle must carry every captured case"
    );
}
