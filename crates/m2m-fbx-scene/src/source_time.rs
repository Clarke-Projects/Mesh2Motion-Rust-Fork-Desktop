//! Source FBX frame-rate metadata. Fractional standard modes are authored
//! rational clocks; fbx-rs 0.1.4 reports rounded f32 decimal labels instead.
//! Match that exact codec observation before projecting the authored clock.
//! Custom rates must round-trip to the original f64 value, never a guess.
use m2m_scene::FrameRate;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{Diagnostic, Scalar};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRateError {
    InvalidEvidence,
    CodecMismatch,
    UnsupportedRate,
    UnsupportedMode,
}
impl FrameRateError {
    pub fn detail(self) -> &'static str {
        match self {
            Self::InvalidEvidence => "invalid or absent authored FBX time-mode evidence",
            Self::CodecMismatch => "FBX time-mode differs from pinned decoder observation",
            Self::UnsupportedMode => "authored FBX TimeMode is not supported by the pinned decoder",
            Self::UnsupportedRate => {
                "FBX frame-rate cannot be represented as a bounded rational clock"
            }
        }
    }
}

fn property<'a>(d: &'a Diagnostic, name: &[u8]) -> Result<Option<&'a Scalar>, FrameRateError> {
    let mut entries = d.evidence.settings.iter().filter(|p| p.name == name);
    let Some(p) = entries.next() else {
        return Ok(None);
    };
    if entries.next().is_some() {
        return Err(FrameRateError::InvalidEvidence);
    }
    match p.values.as_slice() {
        [v] => Ok(Some(v)),
        _ => Err(FrameRateError::InvalidEvidence),
    }
}
fn number(s: &Scalar) -> f64 {
    match *s {
        Scalar::I32(v) => f64::from(v),
        Scalar::I64(v) => v as f64,
        Scalar::F32(v) => f64::from(f32::from_bits(v)),
        Scalar::F64(v) => f64::from_bits(v),
    }
}
const fn rate(numerator: u32, denominator: u32) -> FrameRate {
    FrameRate {
        numerator,
        denominator,
    }
}
fn reduced(n: u32, d: u32) -> FrameRate {
    let (mut a, mut b) = (n, d);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    rate(n / a, d / a)
}
fn custom(fps: f64) -> Result<FrameRate, FrameRateError> {
    if !fps.is_finite() || fps <= 0. {
        return Err(FrameRateError::InvalidEvidence);
    }
    // Standard fractions specified as the custom double are also exact
    // f64 round trips. Do not equate decimal 29.97 with 30000/1001.
    for n in [24_000, 30_000, 60_000, 120_000] {
        if fps == f64::from(n) / 1001. {
            return Ok(rate(n, 1001));
        }
    }
    // Find a decimal fraction that reproduces the precise source double.
    // No threshold or approximate comparison is used.
    for d in [
        1,
        10,
        100,
        1_000,
        10_000,
        100_000,
        1_000_000,
        10_000_000,
        100_000_000,
        1_000_000_000,
    ] {
        let n = (fps * f64::from(d)).round();
        if n >= 1. && n <= f64::from(u32::MAX) && n / f64::from(d) == fps {
            return Ok(reduced(n as u32, d));
        }
    }
    // Binary-authored custom floats whose exact denominator fits the model.
    let bits = fps.to_bits();
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    if raw_exponent > 0 {
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let zeros = mantissa.trailing_zeros();
        let n = mantissa >> zeros;
        let e = raw_exponent - 1023 - 52 + zeros as i32;
        if (-31..0).contains(&e) && n <= u64::from(u32::MAX) {
            let d = 1u32 << (-e);
            if f64::from(n as u32) / f64::from(d) == fps {
                return Ok(rate(n as u32, d));
            }
        }
    }
    Err(FrameRateError::UnsupportedRate)
}

/// Exact standard clock or explicit custom clock, verified against the
/// pinned public decoder observation. Omitted TimeMode preserves the
/// historical decoder-default integer behavior, not a fractional guess.
pub fn qualified_frame_rate(d: &Diagnostic) -> Result<FrameRate, FrameRateError> {
    let observed = d.scene.settings().frames_per_second();
    if !observed.is_finite() || observed <= 0. {
        return Err(FrameRateError::InvalidEvidence);
    }
    let mode = match property(d, b"TimeMode")? {
        None => None,
        Some(Scalar::I32(v)) => Some(i64::from(*v)),
        Some(Scalar::I64(v)) => Some(*v),
        _ => return Err(FrameRateError::InvalidEvidence),
    };
    let (expected, clock) = match mode {
        Some(8 | 9) => (f64::from(29.97f32), rate(30_000, 1001)),
        Some(13) => (f64::from(23.976f32), rate(24_000, 1001)),
        Some(17) => (f64::from(59.94f32), rate(60_000, 1001)),
        // FBX TimeMode 18 is the 120000/1001 clock. The pinned fbx-rs
        // 0.1.4 enum max is 17 and deliberately reports its default 24
        // for mode 18; the independently verified RAW enum authorizes the
        // real rational clock. The animation baker takes our explicit
        // resample_rate and raw KTime range, not this decoder default.
        Some(18) => (24., rate(120_000, 1001)),
        Some(14) => {
            let authored =
                number(property(d, b"CustomFrameRate")?.ok_or(FrameRateError::InvalidEvidence)?);
            (authored, custom(authored)?)
        }
        // Literal fbx-rs 0.1.4 TimeMode table, not a guessed mapping.
        Some(mode @ (0..=7 | 10..=12 | 15..=16)) => {
            let fps = [
                30, 120, 100, 60, 50, 48, 30, 30, 0, 0, 25, 24, 1000, 0, 0, 96, 72,
            ][mode as usize];
            (f64::from(fps), rate(fps, 1))
        }
        Some(_) => return Err(FrameRateError::UnsupportedMode),
        None if observed.fract() == 0. && observed <= f64::from(u32::MAX) => {
            (observed, rate(observed as u32, 1))
        }
        None => return Err(FrameRateError::InvalidEvidence),
    };
    if expected != observed {
        return Err(FrameRateError::CodecMismatch);
    }
    Ok(clock)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_custom_distinguishes_decimal_and_ntsc_and_reduced_rational() {
        assert_eq!(custom(29.97), Ok(rate(2997, 100)));
        assert_eq!(custom(30_000. / 1001.), Ok(rate(30_000, 1001)));
        assert_eq!(custom(25.5), Ok(rate(51, 2)));
        assert_eq!(custom(24.), Ok(rate(24, 1)));
        let f = f64::from(29.97f32);
        let q = custom(f).unwrap();
        assert_eq!(f64::from(q.numerator) / f64::from(q.denominator), f);
        assert!(custom(f64::NAN).is_err());
        assert!(custom(0.).is_err());
        assert!(custom(f64::MAX).is_err());
        assert!(custom(1e-20).is_err());
    }
}
