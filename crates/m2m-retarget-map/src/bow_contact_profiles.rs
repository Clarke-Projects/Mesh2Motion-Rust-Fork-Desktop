//! Source-derived Rust-generated contact bake for the verified bundled Bow clip.
//! A different animation, changed asset, variant, or warp is never admitted.
use serde::Serialize;
pub const SOURCE_ID: &str = "assets/human/animations/bow.glb";
pub const SOURCE_SHA256: &str = "311e5421b721b62b8b7859919d8fa16987bf5354f2515f950b8597d8b35cf50d";
pub const DURATION: f64 = 3.6666667461395264;
pub const TRACK_NAMES: [&str; 3] = [
    "upperarm_l.quaternion",
    "lowerarm_l.quaternion",
    "hand_l.quaternion",
];
const DATA: &[u8] = include_bytes!("../data/bow-contact-profiles.bin");
const INDEX: &[(&str, &str, f64, usize, usize)] = &[
    (
        "mannequin-female",
        "9fefe4da6f3777634929227df04a1cbc8977c2bf1a1b0568e0c3e7c6fe960c68",
        0.0,
        0,
        111,
    ),
    (
        "zombie",
        "118a7ec40fa2a965be1717b91cf8edf1979de7a86fc132d63672ca37d1a795a6",
        0.0,
        5328,
        111,
    ),
];
#[derive(Serialize)]
pub struct ContactProfile {
    pub track_names: [&'static str; 3],
    pub times: Vec<f32>,
    pub tracks: [Vec<f32>; 3],
}
pub fn profile(
    source_id: &str,
    source_sha: &str,
    variant_id: &str,
    model_sha: &str,
    arm_warp: f64,
    duration: f64,
) -> Option<ContactProfile> {
    if source_id != SOURCE_ID || source_sha != SOURCE_SHA256 || duration != DURATION {
        return None;
    }
    let &(_, _, _, offset, count) = INDEX.iter().find(|(id, sha, warp, _, _)| {
        *id == variant_id && *sha == model_sha && *warp == arm_warp
    })?;
    if !matches!(count, 111 | 221) {
        return None;
    }
    let stride = count * 16;
    let bytes = DATA.get(offset..offset + stride * 3)?;
    let tracks = std::array::from_fn(|j| {
        bytes[j * stride..(j + 1) * stride]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect::<Vec<_>>()
    });
    if !tracks.iter().all(|t| {
        t.as_chunks::<4>().0.iter().all(|q| {
            q.iter().all(|v| v.is_finite())
                && (q.iter().map(|v| v * v).sum::<f32>() - 1.).abs() < 1e-5
        })
    }) {
        return None;
    }
    let fps = if count == 221 { 60. } else { 30. };
    let times = (0..count)
        .map(|i| {
            if i == count - 1 {
                DURATION as f32
            } else {
                (i as f64 / fps) as f32
            }
        })
        .collect();
    Some(ContactProfile {
        track_names: TRACK_NAMES,
        times,
        tracks,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_source_variant_and_digest_admission() {
        assert_eq!(INDEX.len(), 2);
        assert_eq!(DATA.len(), 10656);
        for &(id, sha, warp, _, count) in INDEX {
            let p = profile(SOURCE_ID, SOURCE_SHA256, id, sha, warp, DURATION).expect(id);
            assert_eq!(p.times.len(), count);
            assert_eq!(p.times[0], 0.);
            assert_eq!(p.times[count - 1], DURATION as f32);
            assert!(p.times.windows(2).all(|x| x[0] < x[1]));
            assert!(p.tracks.iter().all(|t| t.len() == count * 4));
            assert!(profile(
                "assets/human/animations/idle-a.glb",
                SOURCE_SHA256,
                id,
                sha,
                warp,
                DURATION
            )
            .is_none());
            assert!(profile(SOURCE_ID, "other", id, sha, warp, DURATION).is_none());
            assert!(profile(SOURCE_ID, SOURCE_SHA256, id, "other", warp, DURATION).is_none());
            assert!(profile(SOURCE_ID, SOURCE_SHA256, id, sha, warp + 1., DURATION).is_none());
            assert!(profile(SOURCE_ID, SOURCE_SHA256, id, sha, warp, DURATION + 0.001).is_none());
        }
        let (_, sha, warp, _, _) = INDEX[0];
        assert!(profile(SOURCE_ID, SOURCE_SHA256, "base", sha, warp, DURATION).is_none());
    }
}
