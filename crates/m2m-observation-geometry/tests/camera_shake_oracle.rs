//! Frozen observations of the original TypeScript CameraShake and actual Three
//! PerspectiveCamera. The historical source SHA/revision are in the fixture.
use m2m_observation_geometry::{CameraShakeState, Vec3};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    initial: Vec3,
    trace: Vec<Step>,
}
#[derive(Deserialize)]
struct Step {
    start: Option<Vec<f64>>,
    update: Option<f64>,
    #[serde(rename = "move")]
    move_camera: Option<Vec3>,
    active: bool,
    position: [Value; 3],
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Value {
    Number(f64),
    Special(String),
}

#[test]
fn actual_three_camera_shake_trace() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/camera-shake.json")).unwrap();
    assert_eq!(fixture.cases.len(), 11);
    let mut count = 0;
    for case in fixture.cases {
        let mut position = case.initial;
        let mut state = None;
        for step in case.trace {
            if let Some(args) = step.start {
                state = Some(CameraShakeState::start(
                    position,
                    args.first().copied().unwrap_or(0.02),
                    args.get(1).copied().unwrap_or(0.7),
                ));
            }
            if let Some(delta) = step.update {
                if let Some(next) = state.as_mut().and_then(|state| state.update(delta)) {
                    position = next;
                }
            }
            if let Some(next) = step.move_camera {
                position = next;
            }
            assert_eq!(
                state.is_some_and(|s| s.active),
                step.active,
                "{} step {count}",
                case.name
            );
            for (actual, expected) in position.into_iter().zip(step.position) {
                match expected {
                    Value::Number(v) => {
                        if !step.active {
                            assert_eq!(actual, v, "{} restored/idle step {count}", case.name);
                        } else {
                            assert!(
                                (actual - v).abs() <= 2e-13 * (1.0 + v.abs()),
                                "{} step {count}: {actual} != {v}",
                                case.name
                            );
                        }
                    }
                    Value::Special(v) => {
                        assert_eq!(v, "NaN");
                        assert!(actual.is_nan());
                    }
                }
            }
            count += 1;
        }
    }
    assert_eq!(count, 54);
}

#[test]
fn simultaneous_effects_have_no_shared_state() {
    let mut first = CameraShakeState::start([1.0, 2.0, 3.0], 0.02, 0.7);
    let mut second = CameraShakeState::start([4.0, 5.0, 6.0], 0.1, 0.2);
    assert!(first.update(0.1).is_some());
    assert_eq!(second.update(0.2), Some([4.0, 5.0, 6.0]));
    assert!(!second.active);
    assert!(first.active);
    assert_eq!(second.update(1.0), None);
    assert_eq!(first.update(1.0), Some([1.0, 2.0, 3.0]));
}
