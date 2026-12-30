#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use super::{Interpolation, SkinnedRig};
use std::path::Path;
struct Fingerprint(u64);
impl Fingerprint {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn bytes(&mut self, data: &[u8]) {
        for &byte in data {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn size(&mut self, n: usize) {
        self.bytes(&(n as u64).to_le_bytes());
    }
    fn text(&mut self, text: &str) {
        self.size(text.len());
        self.bytes(text.as_bytes());
    }
    fn float(&mut self, f: f32) {
        self.bytes(&f.to_bits().to_le_bytes());
    }
    fn floats(&mut self, f: &[f32]) {
        self.size(f.len());
        for &v in f {
            self.float(v);
        }
    }
}
fn snapshot_rig(r: &SkinnedRig) -> (u64, usize, usize, usize) {
    let mut h = Fingerprint::new();
    h.size(r.vertices.len());
    for v in &r.vertices {
        h.floats(&v.position);
        h.floats(&v.normal);
        for j in v.joints {
            h.bytes(&j.to_le_bytes());
        }
        h.floats(&v.weights);
        h.floats(&v.tex_coord);
        h.floats(&v.color);
    }
    h.size(r.indices.len());
    for &v in &r.indices {
        h.bytes(&v.to_le_bytes());
    }
    h.size(r.primitive_count);
    h.floats(&r.material.base_color_factor);
    h.bytes(&[u8::from(r.material.double_sided)]);
    if let Some(tex) = &r.material.base_color_texture {
        h.bytes(&[1]);
        h.size(tex.width as usize);
        h.size(tex.height as usize);
        h.size(tex.rgba.len());
        h.bytes(&tex.rgba);
        for (w, he, bytes) in tex.mip_chain() {
            h.size(w as usize);
            h.size(he as usize);
            h.size(bytes.len());
            h.bytes(&bytes);
        }
    } else {
        h.bytes(&[0]);
    }
    h.size(r.joint_names.len());
    for n in &r.joint_names {
        h.text(n);
    }
    h.size(r.joint_nodes.len());
    for &n in &r.joint_nodes {
        h.size(n);
    }
    h.size(r.inverse_bind.len());
    for m in &r.inverse_bind {
        h.floats(&m.to_array());
    }
    h.size(r.nodes.len());
    for n in &r.nodes {
        h.text(&n.name);
        h.floats(&n.translation);
        h.floats(&n.rotation);
        h.floats(&n.scale);
        h.size(n.children.len());
        for &c in &n.children {
            h.size(c);
        }
    }
    h.float(r.duration());
    if let Some(anim) = &r.animation {
        h.bytes(&[1]);
        let mut names: Vec<_> = anim.tracks.keys().collect();
        names.sort();
        h.size(names.len());
        for n in names {
            h.text(n);
            let t = &anim.tracks[n];
            macro_rules! track {
                ($t:expr) => {
                    if let Some(channel) = $t {
                        h.bytes(&[1]);
                        h.bytes(&[match channel.interpolation {
                            Interpolation::Linear => 0,
                            Interpolation::Step => 1,
                        }]);
                        h.floats(&channel.times);
                        h.size(channel.values.len());
                        for values in &channel.values {
                            h.floats(values);
                        }
                    } else {
                        h.bytes(&[0]);
                    }
                };
            }
            track!(&t.translations);
            track!(&t.rotations);
            track!(&t.scales);
        }
    } else {
        h.bytes(&[0]);
    }
    for scale in [0., 0.25, 0.5, 0.75, 1.] {
        let matrices = r.skin_matrices(r.duration() * scale);
        h.size(matrices.len());
        for m in matrices {
            h.floats(&m);
        }
    }
    (h.0, r.vertices.len(), r.indices.len(), r.joint_count())
}

/// Require both the actual meshoptimizer 1.1 SIMD projection fingerprint and
/// the exact previous signed scalar fingerprint, reconstructed by reversing
/// only the independently proved historical rotation lane changes in a test copy.
#[test]
fn all_nine_rig_projection_snapshots_match_signed_quaternion_correction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corrected = include_str!("../tests/fixtures/corrected-rig-projection.tsv");
    let legacy = include_str!("../tests/fixtures/legacy-rig-projection.tsv");
    let pinned =
        include_str!("../../m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv");
    let words = include_str!("../../m2m-glb/tests/fixtures/scalar-to-meshopt11-simd-words.tsv");
    let qualified = include_str!("../tests/fixtures/meshopt11-simd-rig-projection.tsv");
    fn digest(path: &Path) -> String {
        let o = std::process::Command::new("sha256sum")
            .arg(path)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .into()
    }
    assert_eq!(corrected.lines().count(), 9);
    assert_eq!(legacy.lines().count(), 9);
    assert_eq!(pinned.lines().count(), 9);
    assert_eq!(qualified.lines().count(), 9);
    let mut restored_total = 0;
    for (((row, old), pin), current) in corrected
        .lines()
        .zip(legacy.lines())
        .zip(pinned.lines())
        .zip(qualified.lines())
    {
        let fields: Vec<_> = row.splitn(6, '\t').collect();
        let old_fields: Vec<_> = old.splitn(6, '\t').collect();
        let pins: Vec<_> = pin.split('\t').collect();
        let current_fields: Vec<_> = current.split('\t').collect();
        assert_eq!(current_fields.len(), 6);
        assert_eq!(&current_fields[1..], &fields[1..]);
        assert_eq!(fields.len(), 6);
        assert_eq!(pins[2..], fields);
        assert_eq!(&fields[1..], &old_fields[1..]);
        assert_ne!(fields[0], old_fields[0]);
        let model = native_asset_path::resolve(&root, fields[4]);
        let clip = native_asset_path::resolve(&root, fields[5]);
        assert_eq!(digest(&model), pins[0]);
        assert_eq!(digest(&clip), pins[1]);
        let expected = (
            u64::from_str_radix(fields[0], 16).unwrap(),
            fields[1].parse().unwrap(),
            fields[2].parse().unwrap(),
            fields[3].parse().unwrap(),
        );
        let actual = SkinnedRig::load(&model, Some(&clip)).unwrap();
        let mut historical = actual.clone();
        let parsed = m2m_glb::parse_glb(&std::fs::read(&clip).unwrap()).unwrap();
        let j = parsed.json();
        let a = &j["animations"][0];
        let mut seen = std::collections::BTreeSet::new();
        // Locate exact source view row -> rotation sampler/accessor/key and
        // unique actual renderer track, never broad name-only substitution.
        for change in words.lines() {
            let c = change.split('\t').collect::<Vec<_>>();
            if c[0] != fields[5] {
                continue;
            }
            let view = c[1].parse::<usize>().unwrap();
            let row = c[2].parse::<usize>().unwrap();
            let lane = c[3].parse::<usize>().unwrap();
            assert!(lane < 4);
            let before = c[4].parse::<i16>().unwrap();
            let after = c[5].parse::<i16>().unwrap();
            let mut matching = Vec::new();
            for channel in a["channels"].as_array().unwrap() {
                if channel["target"]["path"] != "rotation" {
                    continue;
                }
                let sampler = &a["samplers"][channel["sampler"].as_u64().unwrap() as usize];
                let acc = &j["accessors"][sampler["output"].as_u64().unwrap() as usize];
                if acc["bufferView"].as_u64() != Some(view as u64) {
                    continue;
                }
                let start = acc["byteOffset"].as_u64().unwrap_or(0) as usize;
                assert_eq!(start % 8, 0);
                let n = acc["count"].as_u64().unwrap() as usize;
                if row < start / 8 || row >= start / 8 + n {
                    continue;
                }
                assert_eq!(acc["type"], "VEC4");
                assert_eq!(acc["componentType"], 5122);
                assert_eq!(acc["normalized"], true);
                let node = channel["target"]["node"].as_u64().unwrap() as usize;
                let name = j["nodes"][node]["name"].as_str().unwrap();
                matching.push((node, name, row - start / 8));
            }
            assert_eq!(
                matching.len(),
                1,
                "source rotation row must have exactly one renderer owner"
            );
            let (node, name, key) = matching[0];
            assert_eq!(
                j["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|n| n["name"] == name)
                    .count(),
                1
            );
            assert_eq!(actual.nodes[node].name, name);
            assert!(seen.insert((node, key, lane)), "duplicate restoration");
            let track = historical
                .animation
                .as_mut()
                .unwrap()
                .tracks
                .get_mut(name)
                .unwrap()
                .rotations
                .as_mut()
                .unwrap();
            let value = &mut track.values[key][lane];
            let snorm = |v: i16| (f32::from(v) / 32767.).max(-1.);
            assert_eq!(value.to_bits(), snorm(after).to_bits());
            *value = snorm(before);
        }
        let historical_hash = snapshot_rig(&historical);
        assert_eq!(
            historical_hash, expected,
            "{}: previous whole renderer fingerprint not recovered",
            fields[4]
        );
        let now = snapshot_rig(&actual);
        assert_eq!((now.1, now.2, now.3), (expected.1, expected.2, expected.3));
        if seen.is_empty() {
            assert_eq!(now, expected, "unaffected renderer changed");
        } else {
            assert_ne!(now.0, expected.0, "changed renderer hash did not change");
        }
        restored_total += seen.len();
        assert_eq!(
            now.0,
            u64::from_str_radix(current_fields[0], 16).unwrap(),
            "{}: current qualified projection differs",
            fields[4]
        );
        // Keep exact current rows visible in execution evidence.
        eprintln!(
            "M2M_MESHOPT11_PROJECTION {:016x}\t{}\t{}\t{}\t{}\t{}",
            now.0, now.1, now.2, now.3, fields[4], fields[5]
        );
    }
    assert_eq!(restored_total, 18);
}

#[test]
fn extracted_decoder_error_preserves_renderer_error_category_and_message() {
    let error = m2m_glb::parse_glb(&[]).unwrap_err();
    let renderer_error: crate::RendererError = error.into();
    assert_eq!(
        renderer_error,
        crate::RendererError::InvalidScene("GLB header too short".into())
    );
    assert_eq!(
        renderer_error.to_string(),
        "INVALID_SCENE: GLB header too short"
    );
}
