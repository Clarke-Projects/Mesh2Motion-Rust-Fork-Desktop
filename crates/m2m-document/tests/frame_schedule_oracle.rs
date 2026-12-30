use m2m_document::{frame_times, FrameScheduleError, MAX_FRAME_INTERVALS};
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    schema: String,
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
    length: Option<usize>,
    bits: Option<Vec<u32>>,
    first_bits: Option<u32>,
    last_bits: Option<u32>,
}
fn number(input: &str) -> f64 {
    let n = u64::from_str_radix(input, 16).unwrap();
    f64::from_bits(n.swap_bytes())
}
#[test]
fn shared_schedule_matches_actual_typescript_oracle() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/frame-schedule-oracle.json")).unwrap();
    assert_eq!(oracle.schema, "m2m-frame-schedule-oracle/v1");
    assert_eq!(oracle.cases.len(), 133);
    assert_eq!(MAX_FRAME_INTERVALS, 1_000_000);
    for case in oracle.cases {
        let duration = number(&case.duration_bits);
        let fps = number(&case.fps_bits);
        match frame_times(duration, fps) {
            Ok(times) => {
                for expected in [case.remix, case.retarget] {
                    assert!(expected.error.is_none(), "{}", case.name);
                    assert_eq!(Some(times.len()), expected.length, "{}", case.name);
                    assert_eq!(
                        times.first().map(|t| t.to_bits()),
                        expected.first_bits,
                        "{}",
                        case.name
                    );
                    assert_eq!(
                        times.last().map(|t| t.to_bits()),
                        expected.last_bits,
                        "{}",
                        case.name
                    );
                    if let Some(bits) = expected.bits {
                        assert_eq!(
                            times.iter().map(|t| t.to_bits()).collect::<Vec<_>>(),
                            bits,
                            "{}",
                            case.name
                        );
                    }
                }
                assert!(
                    times.windows(2).all(|pair| pair[0] < pair[1]),
                    "{}",
                    case.name
                );
            }
            Err(error) => {
                let (remix, retarget) = match error {
                    FrameScheduleError::InvalidDuration => {
                        assert!(!duration.is_finite() || duration < 0.);
                        ("Remix requires a finite nonnegative duration and positive frame rate", "Retarget bake requires a finite nonnegative duration and positive frame rate")
                    }
                    FrameScheduleError::InvalidFrameRate => {
                        assert!(
                            duration.is_finite()
                                && duration >= 0.
                                && (!fps.is_finite() || fps <= 0.)
                        );
                        ("Remix requires a finite nonnegative duration and positive frame rate", "Retarget bake requires a finite nonnegative duration and positive frame rate")
                    }
                    FrameScheduleError::UnrepresentableDuration => (
                        "Remix duration is not representable in Float32 keyframe times",
                        "Retarget duration is not representable in Float32 keyframe times",
                    ),
                    FrameScheduleError::FrameLimit => (
                        "Remix exceeds the supported frame count",
                        "Retarget bake exceeds the supported frame count",
                    ),
                };
                assert_eq!(case.remix.error.as_deref(), Some(remix), "{}", case.name);
                assert_eq!(
                    case.retarget.error.as_deref(),
                    Some(retarget),
                    "{}",
                    case.name
                );
            }
        }
    }
}
