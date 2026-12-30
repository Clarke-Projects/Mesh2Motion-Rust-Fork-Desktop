//! Observed original SceneEnvironmentManager validation through actual Three
//! Vector3 and OrbitControls; fixture provenance pinned in its JSON header.
use m2m_observation_geometry::{
    plan_turntable, validate_control_camera, CameraControlError, CameraControlLimits,
};
use serde::Deserialize;

#[derive(Clone, Copy, Debug)]
struct Number(f64);
impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Number(f64),
            Special(String),
        }
        let value = match Wire::deserialize(d)? {
            Wire::Number(v) => v,
            Wire::Special(s) => match s.as_str() {
                "NaN" => f64::NAN,
                "Infinity" => f64::INFINITY,
                "-Infinity" => f64::NEG_INFINITY,
                "-0" => -0.0,
                raw if raw.starts_with("bits:") => f64::from_bits(
                    u64::from_str_radix(&raw[5..], 16).map_err(serde::de::Error::custom)?,
                ),
                _ => return Err(serde::de::Error::custom("unsupported special number")),
            },
        };
        Ok(Self(value))
    }
}
#[derive(Deserialize)]
struct Fixture {
    validation: Vec<ValidationCase>,
    turntable: Vec<TurntableCase>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidationCase {
    name: String,
    controls: Option<Limits>,
    interacting: bool,
    next_turntable: Number,
    position: [Number; 3],
    target: [Number; 3],
    result: String,
}
#[derive(Deserialize)]
struct Limits {
    enabled: bool,
    min: Number,
    max: Number,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurntableCase {
    controls_present: bool,
    speed: Number,
    actual_speed: Number,
    auto_rotate: Option<bool>,
    auto_rotate_speed: Option<Number>,
    target: Option<[Number; 3]>,
    identity_preserved: bool,
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("fixtures/control-camera.json")).unwrap()
}

#[test]
fn actual_three_control_camera_conflict_and_geometry_order() {
    let fixture = fixture();
    assert_eq!(fixture.validation.len(), 468);
    for case in fixture.validation {
        let controls = case.controls.map(|c| CameraControlLimits {
            enabled: c.enabled,
            min_distance: c.min.0,
            max_distance: c.max.0,
        });
        let result = validate_control_camera(
            controls,
            case.interacting,
            case.next_turntable.0,
            case.position.map(|n| n.0),
            case.target.map(|n| n.0),
        );
        let label = match result {
            Ok(()) => "ok",
            Err(CameraControlError::SessionConflict) => "SESSION_CONFLICT",
            Err(CameraControlError::BadRequest) => "BAD_REQUEST",
        };
        assert_eq!(label, case.result, "{}", case.name);
    }
}

#[test]
fn actual_three_turntable_validity_direction_and_target_copy_plan() {
    let fixture = fixture();
    assert_eq!(fixture.turntable.len(), 22);
    let mut previous_controls = None;
    let mut speed: f64 = 0.0;
    let mut auto = false;
    let mut auto_speed: f64 = 2.0;
    let mut target = [2., 0.9, -1.];
    for case in fixture.turntable {
        if previous_controls != Some(case.controls_present) {
            previous_controls = Some(case.controls_present);
            speed = 0.0;
            auto = false;
            auto_speed = 2.0;
            target = [2., 0.9, -1.];
        }
        if let Some(plan) = plan_turntable(case.speed.0) {
            speed = plan.speed;
            if case.controls_present {
                auto = plan.auto_rotate;
                auto_speed = plan.auto_rotate_speed;
                if let Some(next) = plan.target_override {
                    target = next;
                }
            }
        }
        assert_eq!(speed.to_bits(), case.actual_speed.0.to_bits());
        assert_eq!(case.auto_rotate, case.controls_present.then_some(auto));
        assert_eq!(
            case.auto_rotate_speed.map(|v| v.0.to_bits()),
            case.controls_present.then_some(auto_speed.to_bits())
        );
        assert_eq!(
            case.target.map(|v| v.map(|n| n.0)),
            case.controls_present.then_some(target)
        );
        assert!(
            case.identity_preserved,
            "original target object identity must remain intact"
        );
    }
}
