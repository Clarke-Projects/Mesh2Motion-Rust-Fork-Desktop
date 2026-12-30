//! Pure editor write planning; the shared document owner still validates and
//! commits the result against its revision. No DOM, transport, or pose changes.
use crate::{AnimationKeyframe, AnimationProperty, Interpolation, MAX_KEYFRAMES};
use serde::Serialize;

const TIME_MATCH: f64 = 1e-6;
const OVERLAP: f64 = 0.01;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidKeyframePlan;

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MovePlan {
    Overlap,
    Write {
        target: f64,
        keyframes: Vec<AnimationKeyframe>,
    },
}

fn validate(keys: &[AnimationKeyframe], times: &[f64]) -> Result<(), InvalidKeyframePlan> {
    if keys.len() > MAX_KEYFRAMES
        || times.iter().any(|time| !time.is_finite())
        || keys.iter().any(|key| {
            !key.time_seconds.is_finite() || key.values.iter().any(|value| !value.is_finite())
        })
    {
        return Err(InvalidKeyframePlan);
    }
    Ok(())
}

// Number(value.toFixed(4)): calculate the binary rational exactly rather than
// multiply-and-round (which changes half decisions). Above 2^40, half ULP
// exceeds the maximum decimal rounding error, so the parsed value is itself.
fn round_time_4(value: f64) -> f64 {
    let magnitude = value.abs();
    if magnitude >= (1u64 << 40) as f64 {
        return value;
    }
    let bits = magnitude.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa =
        ((bits & ((1u64 << 52) - 1)) | if exponent == 0 { 0 } else { 1u64 << 52 }) as u128;
    let exponent2 = exponent.max(1) - 1023 - 52;
    let shift = -(exponent2 + 4) as u32;
    let numerator = mantissa * 625;
    let rounded = if shift >= 128 {
        0
    } else {
        let q = numerator >> shift;
        let r = numerator & ((1u128 << shift) - 1);
        q + u128::from(r >= (1u128 << (shift - 1)))
    };
    let text = format!("{}.{:04}", rounded / 10_000, rounded % 10_000);
    let parsed = text.parse::<f64>().expect("bounded integer decimal");
    if value.is_sign_negative() {
        -parsed
    } else {
        parsed
    }
}

pub fn move_keyframe(
    keys: &[AnimationKeyframe],
    from: f64,
    to: f64,
    duration: f64,
) -> Result<MovePlan, InvalidKeyframePlan> {
    validate(keys, &[from, to, duration])?;
    let target = round_time_4(to).min(duration).max(0.0);
    if keys.iter().any(|key| {
        (key.time_seconds - from).abs() > TIME_MATCH && (key.time_seconds - target).abs() < OVERLAP
    }) {
        return Ok(MovePlan::Overlap);
    }
    let mut keyframes = keys.to_vec();
    for key in &mut keyframes {
        if (key.time_seconds - from).abs() < TIME_MATCH {
            key.time_seconds = target;
        }
    }
    keyframes.sort_by(|a, b| {
        a.time_seconds
            .partial_cmp(&b.time_seconds)
            .expect("finite times")
    });
    Ok(MovePlan::Write { target, keyframes })
}

pub fn selected_key(
    keys: &[AnimationKeyframe],
    selected: Option<f64>,
) -> Result<Option<AnimationKeyframe>, InvalidKeyframePlan> {
    validate(keys, &[])?;
    if let Some(time) = selected {
        validate(&[], &[time])?;
        Ok(keys
            .iter()
            .find(|key| (key.time_seconds - time).abs() < TIME_MATCH)
            .cloned())
    } else {
        Ok(None)
    }
}

pub fn remove_keyframe(
    keys: &[AnimationKeyframe],
    time: f64,
) -> Result<Option<Vec<AnimationKeyframe>>, InvalidKeyframePlan> {
    validate(keys, &[time])?;
    let Some(first) = keys.first() else {
        return Ok(None);
    };
    let keep = |target: f64| {
        keys.iter()
            .filter(|key| (key.time_seconds - target).abs() >= TIME_MATCH)
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut result = keep(time);
    if result.len() == keys.len() {
        let nearest = keys.iter().fold(first.time_seconds, |best, key| {
            if (key.time_seconds - time).abs() < (best - time).abs() {
                key.time_seconds
            } else {
                best
            }
        });
        result = keep(nearest);
    }
    Ok(Some(result))
}

pub fn upsert_keyframe(
    keys: &[AnimationKeyframe],
    property: AnimationProperty,
    time: f64,
    values: Vec<f64>,
    interpolation: Option<Interpolation>,
) -> Result<Vec<AnimationKeyframe>, InvalidKeyframePlan> {
    validate(keys, &[time])?;
    if values.iter().any(|value| !value.is_finite()) {
        return Err(InvalidKeyframePlan);
    }
    let mut result = keys.to_vec();
    let key = AnimationKeyframe {
        time_seconds: time,
        values,
        interpolation: interpolation.unwrap_or(match property {
            AnimationProperty::Quaternion => Interpolation::Slerp,
            _ => Interpolation::Linear,
        }),
    };
    if let Some(index) = result
        .iter()
        .position(|old| (old.time_seconds - time).abs() < TIME_MATCH)
    {
        result[index] = key;
    } else {
        result.push(key);
    }
    result.sort_by(|a, b| {
        a.time_seconds
            .partial_cmp(&b.time_seconds)
            .expect("finite times")
    });
    Ok(result)
}
