//! Dependency-free exact finite ECMAScript fixed-six key.
//! One numeric owner for rig identity and ordered coincident position grouping.
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedSix {
    negative: bool,
    rounded: u128,
}

impl fmt::Display for FixedSix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.negative { "-" } else { "" };
        write!(
            f,
            "{sign}{}.{:06}",
            self.rounded / 1_000_000,
            self.rounded % 1_000_000
        )
    }
}

/// ECMAScript Number.toFixed(6), finite fixed-point domain only. Negative
/// zero has no sign, but negative nonzero rounded to zero retains the sign.
/// Exponential-format values and nonfinite values are deliberately refused.
pub fn fixed_six(value: f64) -> Option<FixedSix> {
    if !value.is_finite() || value.abs() >= 1e21 {
        return None;
    }
    let raw = value.abs().to_bits();
    let exponent_bits = ((raw >> 52) & 0x7ff) as i32;
    let fraction = raw & ((1_u64 << 52) - 1);
    let (mantissa, exponent) = if exponent_bits == 0 {
        (fraction, -1074)
    } else {
        ((1_u64 << 52) | fraction, exponent_bits - 1075)
    };
    // 53-bit mantissa * 10^6 fits 73 bits; valid |value| < 10^21
    // implies the final scaled integer is below 10^27 and fits u128.
    let scaled = u128::from(mantissa) * 1_000_000;
    let rounded = if exponent >= 0 {
        scaled << exponent as u32
    } else {
        let shift = exponent.unsigned_abs();
        if shift >= 128 {
            0
        } else {
            let quotient = scaled >> shift;
            let remainder = scaled & ((1_u128 << shift) - 1);
            quotient + u128::from(remainder >= (1_u128 << (shift - 1)))
        }
    };
    Some(FixedSix {
        negative: value < 0.0,
        rounded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_format_and_key_domain() {
        for (value, text) in [
            (-0.0, "0.000000"),
            (-f64::from_bits(1), "-0.000000"),
            (f64::from_bits(1), "0.000000"),
            (0.0078125, "0.007813"),
            (-0.0078125, "-0.007813"),
            (1e20, "100000000000000000000.000000"),
        ] {
            assert_eq!(fixed_six(value).unwrap().to_string(), text);
        }
        assert_eq!(fixed_six(-0.0), fixed_six(0.0));
        assert_ne!(fixed_six(-f64::from_bits(1)), fixed_six(0.0));
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e21, -1e21] {
            assert_eq!(fixed_six(value), None);
        }
    }
}
