//! Test-only source-clock candidate. No renderer, application state or owner.
//! Existing strict codec and typed scene tracks; authored source TRS retained
//! from the same parsed bytes, never reconstructed from a matrix.
#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use m2m_glb_scene::{decode, ImportLimits};
use m2m_scene::{Affine64, ChannelValue, Interpolation, Track};
use serde_json::Value;
use std::{path::Path, process::Command};
#[path = "support/source_time.rs"]
mod source_time;
use source_time::{attest, evaluate, lerp, sample, slerp, source_trs, vecn};

fn digest(p: &Path) -> String {
    let o = Command::new("sha256sum").arg(p).output().unwrap();
    assert!(o.status.success());
    String::from_utf8(o.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .into()
}
#[test]
fn actual_pinned_source_clocks_against_frozen_three_worlds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = root.join("crates/m2m-glb/tests/fixtures");
    let receipts: Value = serde_json::from_str(include_str!(
        "../../wgpu-renderer/tests/fixtures/source-world-animated-poses.json"
    ))
    .unwrap();
    let receipts = receipts.as_array().unwrap();
    assert_eq!(receipts.len(), 18);
    assert_eq!(
        digest(
            &root.join("crates/wgpu-renderer/tests/fixtures/source-world-animated-poses.json")
        ),
        "f56974b943fe7493db327a4d4cdfa380686dd229ae23a2b2caee95017bcaeb3a"
    );
    let p = include_str!("../../m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv");
    let w = include_str!("../../m2m-glb/tests/fixtures/meshopt-quaternion-oracle.tsv");
    let mut counts = (0, 0, 0, 0);
    for line in p.lines() {
        let r = line.split('\t').collect::<Vec<_>>();
        let model_path = native_asset_path::resolve(&root, r[6]);
        let clip_path = native_asset_path::resolve(&root, r[7]);
        assert_eq!(digest(&model_path), r[0]);
        assert_eq!(digest(&clip_path), r[1]);
        let model_bytes = std::fs::read(model_path).unwrap();
        let clip_bytes = std::fs::read(clip_path).unwrap();
        let lim = ImportLimits::default();
        let model = decode(&model_bytes, &lim).unwrap();
        let clip = decode(&clip_bytes, &lim).unwrap();
        attest(&model, &clip).unwrap();
        // Test-only second parse to retain raw model TRS and locate independent
        // oracle byte ranges. Future codec adapter should do this in one pass.
        let model_raw = m2m_glb::parse_glb_strict(&model_bytes, &lim.codec).unwrap();
        let clip_raw = m2m_glb::parse_glb_strict(&clip_bytes, &lim.codec).unwrap();
        let rest = model_raw.json()["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(source_trs)
            .collect::<Vec<_>>();
        let native = &clip.scene().clips[0];
        let mut oracle = native.clone();
        let j = clip_raw.json();
        let a = &j["animations"][0];
        // Replace only normalized rotation key bytes with independently
        // decoded WASM oracle values in this test copy; no native normalization
        // or world-receipt patching. Translation/scale stay the codec values.
        let row = w
            .lines()
            .find(|line| line.split('\t').next() == Some(r[7]))
            .unwrap()
            .split('\t')
            .collect::<Vec<_>>();
        let view = row[1].parse::<usize>().unwrap();
        let total = row[2].parse::<usize>().unwrap();
        let fixture = fixtures.join(row[3]);
        assert_eq!(digest(&fixture), row[4]);
        let bytes = std::fs::read(fixture).unwrap();
        assert_eq!(bytes.len(), total * 8);
        let mut max_key = 0_f64;
        let mut key_diffs = 0;
        assert_eq!(
            oracle.channels.len(),
            a["channels"].as_array().unwrap().len()
        );
        for (c, raw) in oracle
            .channels
            .iter_mut()
            .zip(a["channels"].as_array().unwrap())
        {
            assert_eq!(
                c.node.index(),
                raw["target"]["node"].as_u64().unwrap() as usize
            );
            if let ChannelValue::Rotation(t) = &mut c.values {
                assert_eq!(raw["target"]["path"], "rotation");
                let sampler = &a["samplers"][raw["sampler"].as_u64().unwrap() as usize];
                let acc = &j["accessors"][sampler["output"].as_u64().unwrap() as usize];
                assert_eq!(acc["bufferView"], view);
                assert_eq!(acc["componentType"], 5122);
                assert_eq!(acc["normalized"], true);
                assert_eq!(acc["type"], "VEC4");
                assert_eq!(acc["count"], t.keys.len());
                let start = acc["byteOffset"].as_u64().unwrap_or(0) as usize;
                assert_eq!(start % 8, 0);
                assert!(start + t.keys.len() * 8 <= bytes.len());
                for (i, key) in t.keys.iter_mut().enumerate() {
                    for k in 0..4 {
                        let b = start + i * 8 + k * 2;
                        let v = i16::from_le_bytes([bytes[b], bytes[b + 1]]);
                        let x = f64::from((f64::from(v) * (1. / 32767.)) as f32);
                        let d = (x - key.value[k]).abs();
                        max_key = max_key.max(d);
                        key_diffs += usize::from(d != 0.);
                        key.value[k] = x;
                    }
                }
            }
        }
        let family = r[6].split('/').nth(3).unwrap();
        assert_eq!(max_key, 0., "exact decoder mismatch {family}");
        assert_eq!(key_diffs, 0, "exact decoder mismatch {family}");
        assert!(evaluate(&model, &rest, native, f64::NAN).is_err());
        assert!(evaluate(&model, &rest, native, native.duration + 1.).is_err());
        eprintln!("{family} reference rotation-key differences {key_diffs} max {max_key:.12e}");
        let matching = receipts
            .iter()
            .filter(|v| v["request"]["source_sha256"] == r[0])
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 2, "source receipt coverage {family}");
        for receipt in matching {
            let t = receipt["time"].as_f64().unwrap();
            let req = &receipt["request"];
            assert_eq!(req["source_sha256"], r[0]);
            assert_eq!(
                req["source_path"],
                r[6].strip_prefix("mesh2motion-app/static/").unwrap()
            );
            let rows = req["nodes"].as_array().unwrap();
            let nw = evaluate(&model, &rest, native, t).unwrap();
            let ow = evaluate(&model, &rest, &oracle, t).unwrap();
            assert_eq!(nw.len(), rows.len());
            assert_eq!(ow.len(), rows.len());
            let mut max_oracle = 0_f64;
            let mut max_native = 0_f64;
            let mut max_palette = 0_f64;
            let mut packed_nonzero_diffs = 0;
            let mut packed_signed_zero_diffs = 0;
            let mut max_packed = 0_f64;
            let stored = rows
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    assert_eq!(row["source_node_id"], i);
                    Affine64(vecn(&row["world"]))
                })
                .collect::<Vec<_>>();
            for ((n, o), s) in nw.iter().zip(&ow).zip(&stored) {
                max_oracle = max_oracle.max(o.max_abs_difference(*s));
                max_native = max_native.max(n.max_abs_difference(*s));
            }
            // Model IBM is authoritative. Detached clip IBM is NOT substituted.
            let skin = &model.scene().skins[0];
            let ibm = skin.inverse_bind_palette.as_ref().unwrap();
            for (&id, &b) in skin.joints.iter().zip(ibm) {
                let expected = stored[id.index()].compose(b);
                let actual = nw[id.index()].compose(b);
                let from_oracle = ow[id.index()].compose(b);
                assert!(expected.max_abs_difference(from_oracle) <= 1e-10);
                max_palette = max_palette.max(actual.max_abs_difference(expected));
                for (n, e) in actual.0.into_iter().zip(expected.0) {
                    let (n, e) = (n as f32, e as f32);
                    assert!(n.is_finite() && e.is_finite());
                    if n.to_bits() != e.to_bits() {
                        if n == 0. && e == 0. {
                            packed_signed_zero_diffs += 1;
                        } else {
                            packed_nonzero_diffs += 1;
                        }
                    }
                    max_packed = max_packed.max((f64::from(n) - f64::from(e)).abs());
                }
                counts.2 += 1;
            }
            // Both native and independent decoded-oracle evaluation must
            // match actual Three source receipt; packed numeric pose parity is
            // exact, and signed zero representation is explicitly counted.
            assert!(
                max_oracle <= 1e-12,
                "{family} source-clock oracle mismatch {max_oracle}"
            );
            assert!(max_native <= 1e-12, "{family} native source-time mismatch");
            assert_eq!(packed_nonzero_diffs, 0, "{family} packed palette mismatch");
            eprintln!("{family} t={t:.12} worlds={} oracle={max_oracle:.12e} native={max_native:.12e} unrounded_palette={max_palette:.12e} packed_max={max_packed:.12e} packed_nonzero_diffs={packed_nonzero_diffs} packed_signed_zero_diffs={packed_signed_zero_diffs}",nw.len());
            counts.0 += 1;
            counts.1 += nw.len();
        }
        counts.3 += key_diffs;
    }
    assert_eq!(counts, (18, 1046, 1008, 0));
    eprintln!(
        "D1_SOURCE_TIME_CPU samples={} worlds={} palettes={} rotation_key_differences={}",
        counts.0, counts.1, counts.2, counts.3
    );
}

#[test]
fn narrow_source_profile_endpoints_steps_signed_scale_and_refusals() {
    use m2m_scene::Key;
    let key = |time, value| Key {
        time,
        value,
        in_tangent: None,
        out_tangent: None,
    };
    let mut track = Track {
        interpolation: Interpolation::Step,
        keys: vec![key(0.2, [1., 2., 3.]), key(0.8, [4., 5., 6.])],
    };
    assert_eq!(sample(&track, 0., lerp).unwrap(), [1., 2., 3.]);
    assert_eq!(sample(&track, 0.799, lerp).unwrap(), [1., 2., 3.]);
    assert_eq!(sample(&track, 0.8, lerp).unwrap(), [4., 5., 6.]);
    assert_eq!(sample(&track, 1., lerp).unwrap(), [4., 5., 6.]);
    track.interpolation = Interpolation::Linear;
    let mid = sample(&track, 0.5, lerp).unwrap();
    assert!(mid
        .iter()
        .zip([2.5, 3.5, 4.5])
        .all(|(a, b)| (a - b).abs() < 1e-14));
    track.interpolation = Interpolation::CubicSpline;
    assert!(sample(&track, 0.5, lerp).is_err());
    let source =
        serde_json::json!({"translation":[1.,2.,3.],"rotation":[0.,0.,0.,1.],"scale":[-2.,3.,4.]});
    assert_eq!(
        source_trs(&source).unwrap().affine().0,
        [-2., 0., 0., 0., 3., 0., 0., 0., 4., 1., 2., 3.]
    );
    assert!(source_trs(
        &serde_json::json!({"matrix":[1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.]})
    )
    .is_none());
    // Raw admitted quantization residual is preserved at an endpoint.
    assert_eq!(
        slerp([0., 0., 0., 0.99999], [0., 0., 0., 1.], 0.),
        [0., 0., 0., 0.99999]
    );
}
