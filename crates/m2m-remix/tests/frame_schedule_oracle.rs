use m2m_remix::{frame_times, RemixError, MAX_FRAME_INTERVALS};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Oracle {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    duration_bits: String,
    fps_bits: String,
    remix: Expected,
    retarget: Expected,
}
#[derive(Deserialize)]
struct Expected {
    error: Option<String>,
    sha256: Option<String>,
}
fn number(input: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(input, 16).unwrap().swap_bytes())
}
#[test]
fn remix_wrapper_preserves_exact_schedule_bytes_and_refusals() {
    let oracle: Oracle = serde_json::from_str(include_str!(
        "../../m2m-document/tests/fixtures/frame-schedule-oracle.json"
    ))
    .unwrap();
    assert_eq!(oracle.cases.len(), 133);
    assert_eq!(MAX_FRAME_INTERVALS, 1_000_000);
    for case in oracle.cases {
        let duration = number(&case.duration_bits);
        let fps = number(&case.fps_bits);
        match frame_times(duration, fps) {
            Ok(times) => {
                let mut digest = Sha256::new();
                for time in times {
                    digest.update(time.to_bits().to_le_bytes());
                }
                let digest: String = digest
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                assert_eq!(case.remix.sha256.as_ref(), Some(&digest), "{}", case.name);
                assert_eq!(
                    case.retarget.sha256.as_ref(),
                    Some(&digest),
                    "{}",
                    case.name
                );
            }
            Err(error) => {
                let expected = match error {
                    RemixError::InvalidDuration => {
                        assert!(!duration.is_finite() || duration < 0.);
                        "Remix requires a finite nonnegative duration and positive frame rate"
                    }
                    RemixError::InvalidFrameRate => {
                        assert!(
                            duration.is_finite()
                                && duration >= 0.
                                && (!fps.is_finite() || fps <= 0.)
                        );
                        "Remix requires a finite nonnegative duration and positive frame rate"
                    }
                    RemixError::UnrepresentableDuration => {
                        "Remix duration is not representable in Float32 keyframe times"
                    }
                    RemixError::FrameLimit => "Remix exceeds the supported frame count",
                    _ => panic!("{}: unexpected error: {error:?}", case.name),
                };
                assert_eq!(case.remix.error.as_deref(), Some(expected), "{}", case.name);
            }
        }
    }
}
