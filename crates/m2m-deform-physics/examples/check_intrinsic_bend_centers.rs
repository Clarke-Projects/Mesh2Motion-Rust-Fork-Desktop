//! External held-out QA sample reader. No source geometry or model identifiers
//! in the constitutive API; this does not create, discover, or animate rods.
use m2m_deform_physics::intrinsic_rod_bend::{IntrinsicBendDomain, IntrinsicRestBend};
use std::collections::BTreeMap;
type V = [f64; 3];
// Numeric qualification coefficient only; never inferred from held-out shape.
const B: f64 = 1.;
const DOMAIN: IntrinsicBendDomain = IntrinsicBendDomain {
    minimum_segment_m: 1e-5,
    minimum_turn_sine: 1e-6,
};
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn norm(a: V) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn angle(p: [V; 3]) -> f64 {
    let a = sub(p[1], p[0]);
    let b = sub(p[2], p[1]);
    let dot = a.iter().zip(b).map(|(&x, y)| x * y).sum::<f64>();
    (dot / (norm(a) * norm(b))).clamp(-1., 1.).acos()
}
fn energy_reference(rest: [V; 3], current: [V; 3]) -> f64 {
    let dual = (norm(sub(rest[1], rest[0])) + norm(sub(rest[2], rest[1]))) / 2.;
    B / (2. * dual) * (angle(current) - angle(rest)).powi(2)
}
fn rotate(v: V) -> V {
    let (sx, cx) = (-0.41f64).sin_cos();
    let (sz, cz) = (0.63f64).sin_cos();
    let w = [v[0], cx * v[1] - sx * v[2], sx * v[1] + cx * v[2]];
    [cz * w[0] - sz * w[1], sz * w[0] + cz * w[1], w[2]]
}
fn rigid(v: V) -> V {
    let r = rotate(v);
    [r[0] + 3.1, r[1] - 2.4, r[2] + 1.2]
}
fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("held-out group/bin/XYZ f64-bit TSV path");
    let file = std::fs::read_to_string(path).unwrap();
    let mut groups: BTreeMap<String, Vec<V>> = BTreeMap::new();
    for line in file.lines() {
        let f: Vec<_> = line.split('\t').collect();
        assert_eq!(f.len(), 5);
        let rows = groups.entry(f[0].into()).or_default();
        assert_eq!(rows.len(), f[1].parse::<usize>().unwrap());
        rows.push(std::array::from_fn(|i| {
            f64::from_bits(u64::from_str_radix(f[i + 2], 16).unwrap())
        }));
    }
    let mut tested = 0;
    for (group, points) in groups {
        let mut max_fd = 0f64;
        let mut max_covariance = 0f64;
        let mut max_rest_energy = 0f64;
        for rows in points.windows(3) {
            let rest: [V; 3] = rows.try_into().unwrap();
            let b = IntrinsicRestBend::from_reviewed_rest(rest, B, DOMAIN).unwrap();
            let r = b.evaluate(rest).unwrap();
            assert_eq!(r.energy_j, 0.);
            assert_eq!(r.gradient_n, [[0.; 3]; 3]);
            let rr = b.evaluate(rest.map(rigid)).unwrap();
            max_rest_energy = max_rest_energy.max(rr.energy_j);
            assert!(rr.energy_j < 1e-22);
            let min = b.rest_lengths_m()[0].min(b.rest_lengths_m()[1]);
            // Same deterministic numeric perturbation policy for every sample.
            // Not a fitted material response or an authored whisker clip.
            let mut deformed = rest;
            deformed[1][1] += 0.01 * min;
            let e = b.evaluate(deformed).unwrap();
            let rigid_eval = b.evaluate(deformed.map(rigid)).unwrap();
            assert!((e.energy_j - rigid_eval.energy_j).abs() < 1e-10);
            let h = min * 1e-6;
            for j in 0..3 {
                let expected = rotate(e.gradient_n[j]);
                for (k, &expected_component) in expected.iter().enumerate() {
                    let mut plus = deformed;
                    let mut minus = deformed;
                    plus[j][k] += h;
                    minus[j][k] -= h;
                    let fd =
                        (energy_reference(rest, plus) - energy_reference(rest, minus)) / (2. * h);
                    let actual = e.gradient_n[j][k];
                    max_fd = max_fd.max((actual - fd).abs());
                    assert!(
                        (actual - fd).abs() <= 1e-7 + 2e-6 * actual.abs().max(fd.abs()),
                        "{group}: bad gradient"
                    );
                    let error = (rigid_eval.gradient_n[j][k] - expected_component).abs();
                    max_covariance = max_covariance.max(error);
                    assert!(error < 1e-9);
                }
            }
            tested += 1;
        }
        println!("{group}: {} samples; max rigid-rest E {max_rest_energy:e} J; FD error {max_fd:e} N; covariance error {max_covariance:e} N",points.len());
    }
    assert!(tested > 0);
    println!("Held-out analytical triplets={tested}, no simulation or clip output");
}
